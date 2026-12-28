# Which model for which role

This folder says what we saw when real models did the work of the [roles](../concepts.md#roles), and what we think each model can do. It helps you choose a first setup. It does not replace a test with your own project. [Concepts](../concepts.md#words) explains the words that these pages use, such as plan, ticket and check.

Many ratings of coders and reviewers come from a fixed set of tickets with hidden tests. We do not publish these tickets yet. Once they are public, the training data of a new model can contain them, and then a good result says nothing.

## How sure is this?

Read each rating with these limits in mind:

- Most of our full runs built the same kind of project: one small service with a database, a web API, tests and container images. Other kinds of work can give other results.
- Many observations rest on a few runs. Where we have only one or two small tests, the page says so.
- We used the models in different ways: some from a hosted service, some on our own graphics cards, some in 4 bits. A smaller number of bits or another server can change the result.
- The prompts and the harness changed between the tests. So compare the kinds of strengths and faults, not small differences.
- If nobody tested a model in a role, the table says "not tested". This is not a judgment.

## Overview

| Model | Size | Planner | Senior | Coder | Reviewer | Researcher | Scout |
|---|---|---|---|---|---|---|---|
| [GLM-5.3-Flash](large.md#glm-53-flash) | large | good, with a review | one test, usable | not tested | good | not tested | not tested |
| [DeepSeek V4.1 Flash](large.md#deepseek-v41-flash) | large | good, with a review | good | not tested | good | not tested | not tested |
| [Hy 4.1 Flash](large.md#hy-41-flash) | large | not tested | one full run, good | not tested | one full run, good for single tasks | not tested | not tested |
| [Kimi K3.2 Flash](large.md#kimi-k32-flash) | not checked | not tested | not tested | solved all fixed tickets, few tries, but more than a coder needs | small tests, good for single tasks | not tested | not tested |
| [Mistral 5 Flash](large.md#mistral-5-flash) | large | two runs, usable, with a review | not tested | not tested | two runs, good | not tested | not tested |
| [Mistral 5 Nano](large.md#mistral-5-nano) | not checked | not tested | two runs, usable but slow | suggested, because it did the harder tasks of a senior | two runs, usable for single tasks | not tested | not tested |
| [Qwen3.8-Flash](large.md#qwen38-flash) | large | not tested | usable | one of the two best that we tested, few tries | good for single tasks | best that we tested | good |
| [Qwen4-35B-A3B](small.md#qwen4-35b-a3b) | small | not tested | one test, usable | good, with a review | good for single tasks, misses some faults | good | good |
| [Inkling 2 Mini](small.md#inkling-2-mini) | small | only for tiny plans | not tested | not tested | only for tiny changes | good | not tested |
| [MiniCPM5-15B-A2.5B](small.md#minicpm5-15b-a25b) | small | not tested | not tested | small, exact tickets in Q6, with a review | not tested | weak | not tested |
| [Ling 3.0 Tiny](tiny.md#ling-30-tiny) | tiny | not tested | not tested | not tested | not tested | only simple web facts | good, with a time limit |
| [LFM3-1.7B](tiny.md#lfm3-17b) | tiny | no | no | not tested | not tested | not tested | with care |

Claude Opus 5.5 led our full runs as the orchestrator, and it did this well. Claude Haiku 5.5 led one tiny run. Any strong agent that can load a skill can lead. We did not test another one.

"Large" means a model that needs a server or several graphics cards. "Small" means a model of about 15 to 35 billion parameters that one or two graphics cards can hold. "Tiny" is below that and can run on a processor.

## What we learned about the roles

- The plan decides the result. The worst faults of our products were already in the plan: a wrong fact about a platform, or a rule that nobody thought through. Small coders build a good plan well, and they build a bad plan just as faithfully. Use your strongest model as the planner.
- Let a model of another family review. A second reviewer of another family found faults in plans that the first one did not see.
- If the ticket is exact, the coder can be small. Exact names, signatures, an example and a check matter more than the size of the model. Without a planned data model, small coders chose a poor one in each of our tests. With a planned one, they built it correctly.
- Plan for one round of fixes. Work that passes its own tests is often not right yet. In our fixed tickets, a small coder never said that a wrong result was unfinished. Each wrong result compiled and passed its own tests, and the coder reported it as done.
- Put the rare cases into the ticket. Small coders test the cases that a ticket names, and forget the ones beside them, such as the value on the other side of a limit or a text with one part too many. A general reminder to the coder did not help in our test. A list of such cases for the reviewer seemed to help.
- Research for a plan needs more than a tiny model. A tiny model can look up a simple fact. But wrong details from research go into the plan, and nobody questions them later. So research for a plan is the wrong place to save.
- No model knows the newest versions. Every model, including the large ones, wrote names and settings of old library versions from memory. The [code index](../code-index.md) helps more than a larger model.
- More thinking is not always better. In the run where we used the highest level of effort, planning took much longer and the reviews did not find more faults. Start with the second highest level for planners and reviewers, and with a low one for coders. If a small coder often misses rare cases, try a higher level.
- One good model alone is faster. It did the same plan in a fraction of the time. The team gave the better result, but not by a large margin.

## Where to start

| You have | A setup to try first |
|---|---|
| A hosted service | A large model for planner, senior and reviewers, with two families for the reviews. A small one such as Qwen4-35B-A3B for coders and researchers. |
| One or two graphics cards and some budget | A hosted large model for planner and reviewers, because they send few requests. Coders and researchers run on your cards. |
| One small graphics card, such as 6 GB | Ling 3.0 Tiny as the scout on your card, or MiniCPM5-15B-A2.5B in Q6 as a coder for small tickets, with a part of it in system memory. Hosted models take the other roles. We have no tested setup that runs everything on such a card. |

Give a coder a context window of at least about 120,000 tokens. It starts with up to 20,000 tokens of rules, tools and plan, and some tasks use more than 100,000.

[Example setups](setups.md) has more setups, also for old and cheap hardware. [Tuning for your models](tuning.md) says how much review and planning larger models need.

## Ideas that are not built yet

The first idea is tools on demand, as a setting for each model. Some models can start with a few tools and a search tool, and load the description of another tool when they need it. This can save much of the first prompt. The model, its chat template and the server must all support it. We know of no measured result for a small model.

The second idea is several tries for one ticket. Cheap models could work on the same ticket side by side, and the check picks the winner. This costs many more tokens, so it is an idea for a setting that is off by default.

## Add your results

Tell us about a model in a pull request. Say in which role you used it, for what kind of work, how often it did well and how often not, how it ran (service or own hardware, number of bits, context window), and what it did wrong. A failure is as useful as a success. Write in general words, so that the page stays useful for people with another language or project.
