# Large models

These models need a server or several graphics cards. We used them through hosted services and on a server. Read [how sure we are](README.md#how-sure-is-this) first.

## GLM-5.3-Flash

GLM-5.3-Flash is good as planner, as reviewer of plans and as final reviewer. We used it in these roles in most of our full runs.

It does well:

- It turns a goal of many requirements into a plan that the plan check (`scratchcrew plan check`) accepts, with tasks that run side by side.
- It follows a long and strict form. Small plans often pass the plan check at once, and large ones need a few corrections.
- As a final reviewer it starts the product and checks each requirement with a command. It found a serious fault that all tests and earlier reviews missed.

Watch out for:

- It states facts about platforms and versions that it did not check. A few of them were in each plan.
- It plans too little time for hard tasks. Some of them took two to four times as long as planned.
- It writes checks that cannot fail, such as a search for a text in place of a test.
- As a final reviewer it can call a requirement "not checkable" although a tool for the check is there.
- When it revises a plan, it can drop a good rule to answer a finding.

Once it also built a whole small service alone from a finished plan. The result was usable and a little weaker than that of a team.

Our advice: always let a model of another family review its plans, and expect two to five rounds.

## DeepSeek V4.1 Flash

DeepSeek V4.1 Flash is good as planner with a review, as senior, as reviewer of single tasks and as reviewer of plans.

It does well:

- As planner in two full runs it wrote plans of about thirty tasks that many coders could run side by side. Each plan needed two or three rounds of review first.
- It solves hard tasks with several unknowns, such as a first build setup or a fault in the environment.
- Its reviews of single tasks are exact. In the run where we checked every demand for a fix, each one named a real fault.
- As second reviewer of a plan it found more serious faults than the first reviewer.

Watch out for:

- It reads a lot itself and rarely gives work to helpers. Its context grew to several hundred thousand tokens in long tasks, so give it a large context window.
- It sometimes uses a wrong name for an argument of a tool. It corrects this after the error.
- Its own work needs a review too. More than half of its tasks got at least one demand for a fix, and it had the hardest tasks.
- Its highest level of effort costs about 50 percent more thinking tokens, and we saw no better reviews.

## Hy 4.1 Flash

Hy 4.1 Flash is good as reviewer of single tasks and as senior. We used it in these two roles through OpenCode Go, in one full run that built a small service, and as senior in two small tests after it. We did not test it in another role.

It does well:

- As reviewer of single tasks it sent back 6 of 28 results. Most of its demands for a fix came with the exact case that fails, such as three calls in a row that break a unique index.
- It writes open questions beside its findings and says what it did not check. One of these questions was a real fault, and a later review confirmed it.
- As senior it finished each task that its ticket allowed it to finish, among them the first build setup of the project.
- As senior in a join it fixed small mismatches between the parts in a few lines. It reported a missing feature as blocked and did not build it.
- It uses the tools well. About one in a hundred of its calls failed.

Watch out for:

- As reviewer it passed three tasks with a fault that a later review of the whole found: a build command in the CI that cannot work, an error on a very large page number, and a wrong API document. It had said of the document that it did not read it. So keep the review of the whole change.
- It sent one result back only because a test for one more input was missing.

## Kimi K3.2 Flash

Kimi K3.2 Flash is good as reviewer of single tasks, and this is the role that we suggest for it. It also solves our fixed tickets as a coder, but Qwen3.8-Flash does so too, and an exact ticket needs no stronger model. We tested it in these two roles through OpenCode Go, in small tests outside a full run. We did not test it in another role.

It does well:

- As a coder it solved all nine of our fixed tickets alone, without a review, with the effort `low` and again with `high`. Each ticket had one try at each level.
- The effort `low` is enough for exact tickets. With `high` it wrote about twice as much and solved no more.
- As reviewer of single tasks we gave it ten changes of a finished run. It found a crash on a unique index, a missing test and a container in the wrong network. Its demands for a fix name the case that fails and a small fix.
- It also demanded a fix for an API document that lists wrong addresses. The reviewer of that run had only noted it.
- It uses the tools well. One or two in a hundred of its calls failed.

Watch out for:

- As reviewer it passed database credentials that did not match the configuration template of the plan, in two of two tries. In two reviews of a CI workflow it did not report a build command that cannot work.
- Two reviews of the same change can differ. In one of the two reviews of the CI workflow it found a fault at the start of the database, and in the other one it found nothing. So keep the review of the whole change.

## Mistral 5 Flash

Mistral 5 Flash is usable as planner with a review, and good as reviewer of plans and of a whole change. We used it through the API of Mistral in two runs: one small change to an existing project, and one full run that built a small service.

It does well:

- It plans fast. In the full run its first plan of 22 tasks was ready sooner than the plans of DeepSeek V4.1 Flash in our earlier runs.
- Its plans are short. For the same change it wrote about two thirds of the text that DeepSeek V4.1 Flash wrote, with the same tasks.
- It gives reading to helpers when the prompt asks for it.
- Its final review of the full run found real faults in the code, with the case that shows each one.

Watch out for:

- Its plan for the full run held checks that could not pass before other tasks were merged. The orchestrator had to change them during the run.
- As reviewer of a plan it asks to split many tasks. One review asked to split four of seven.
- It quotes with typographic quotes, where other models use code marks.
- Its server refuses the request field `store` and a message field `reasoning_content`. Set `send_store = false` for its endpoint. crewhand, the harness of the workers, reads its thinking parts and sends them back by itself.
- We did not measure its cost. It sent about a hundred million input tokens in the full run, most of them from the cache.

## Mistral 5 Nano

Mistral 5 Nano is usable as senior and as reviewer of single tasks, but it was slow in our runs. We used it in two runs, and we did not check its size.

We also suggest it as coder. It did not run in that role, but a senior writes code like a coder and gets the harder tasks.

It does well:

- As senior it finished its tasks in both runs, including a first build setup, and no task used up its tries.
- As reviewer of single tasks it works with helpers and asks the same helper again when an answer leaves a question open.

Watch out for:

- It needs many requests. In the small run its senior tasks took about five times the requests of DeepSeek V4.1 Flash for a change of the same kind, and two tasks ran for more than a hundred minutes. That run did not send the thinking of the model back to it. A later version of crewhand does.
- As reviewer of single tasks it started more than a hundred helpers in the full run and still did much of their reading again itself. Reviews were the second largest cost of that run. `helper_roles = []` for the role `task-reviewer` takes its helpers away.
- Both runs had other faults that cost time, so we cannot say how much of the slowness is the model.

## Qwen3.8-Flash

Qwen3.8-Flash is the best researcher that we tested, and one of the two best coders on our fixed tickets, next to Kimi K3.2 Flash. It is usable as senior and good as reviewer of single tasks.

It does well:

- It gave the most correct facts in our test of research questions, close to all of them, and it stayed fast with many requests at once.
- Alone, with a finished plan, it built a whole small service in about a third of the time of a team. The result was a little weaker than that of the team.
- As a coder it solved all nine of our fixed tickets alone, without a review, including the ones that smaller models often fail. Each ticket had one try. It took about twice as long as Qwen4-35B-A3B and wrote about twice as much.
- As reviewer of single tasks it found real faults.

Watch out for:

- As a senior it needed very long sessions for tasks that were too large.
- As a reviewer it spent rounds on comments and small points.

A strongly reduced version on one graphics card and system memory did one small review for us. It worked, but it took a long time to load. This is too little to judge it.

## Ling 3.2 Air

We got no usable result. We tried it as a coder at the only hosted service that offered it. In each ticket it thought in endless loops and wrote no working code, even with the sampling values of its makers. We cannot say whether the model or the service is the cause.
