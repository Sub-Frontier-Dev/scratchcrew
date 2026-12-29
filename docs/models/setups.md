# Example setups

`scratchcrew` does not need one large machine. The roles differ in what they ask of a model, so you can put each role where it is cheapest. This page gives setups to start from.

Each part says how sure we are:

- *Our runs used this* means that we built a service this way in full runs.
- *Tested in its role* means that we tested the model in this role, in smaller tests. It works if nothing larger is there.
- *Not tested* means that we expect it to work from what we and others saw, but we did not run it.

We name graphics cards here to give a size. We give no speeds: they depend on your cards, your server and your settings.

## What each role asks for

| Role | Sessions at once | What matters |
|---|---|---|
| Orchestrator, the agent that leads the run | one | The strongest model that you can use. It reads one long conversation. |
| Planner, plan reviewer | one or two | Strength, not speed. It sends few requests. |
| Senior, task reviewer | a few | Strength, and a prompt cache, because it reads much. |
| Coder | many | Many sessions side by side. A small model does this well from an exact ticket. |
| Researcher, scout | many | Many short sessions. The smallest models fit here. |

So a hosted model for the planner costs little money, because it sends few requests. The orchestrator is different: it reads its own long conversation again at each step, and in our runs it cost about as much as all workers together. So a subscription fits it better than a price for each token. The coders and researchers send most of the requests, and a small local model can do their work.

## A mix of hosted and local models

If you cannot run a model locally at all, we recommend that you use it through a cloud subscription. With a subscription, you can also start with hosted models for all roles and move the coders and researchers to your own cards later.

- Planner and plan reviewer: DeepSeek V4.1 Flash, for example through a subscription such as OpenCode Go. *Our runs used this.*
- A second plan reviewer of another family, such as GLM-5.3-Flash. *Our runs used this.*
- Senior and task reviewer: DeepSeek V4.1 Flash. *Our runs used this.*
- Another senior and task reviewer: Hy 4.1 Flash. *One full run used this.* See [Hy 4.1 Flash](large.md#hy-41-flash).
- Another task reviewer: Kimi K3.2 Flash. *Tested in its role.* See [Kimi K3.2 Flash](large.md#kimi-k32-flash).
- Another planner and reviewer: Mistral 5 Flash, with Mistral 5 Nano as senior and task reviewer. *Two runs used this*: one full run and one small change to an existing project. It works, but the runs were not faster than with DeepSeek V4.1 Flash, and we cannot compare them fairly yet. See [Mistral 5 Flash](large.md#mistral-5-flash).
- Orchestrator: Claude Code. *Our runs used this.* Another strong hosted model, such as GLM 5.4 Max or Kimi 3.1 Pro, can lead in an agent that can load a skill. *Not tested.*
- Coders: Qwen3.8-Flash. *Tested in its role.* It solved all nine of our fixed tickets for coders alone, in one try each. It is also the best researcher that we tested. See [Qwen3.8-Flash](large.md#qwen38-flash).
- Other coders: Mistral 5 Nano. We suggest it because it did the harder tasks of a senior in two runs. *Not tested* as a coder. See [Mistral 5 Nano](large.md#mistral-5-nano).
- Coders, researchers and scouts on a small model: Qwen4-35B-A3B. *Our runs used this*, from a hosted service. It solved about three of four of the fixed tickets alone, so it needs the reviews more. On your own cards it is the same model, so the result depends on the number of bits and on your server.

## All workers on your own cards

- Researchers and scouts: Ling 3.0 Tiny on one 8 GB card. If the server handles many requests at once, one old card serves several researchers side by side. See [which server](#which-server). *Tested in its role*: good as a scout, and as a researcher only for simple web facts. See [tiny models](tiny.md#ling-30-tiny).
- Coders: MiniCPM5-15B-A2.5B or Qwen4-35B-A3B on one card with 12 to 16 GB, such as a Tesla V100 16 GB, a Radeon Instinct MI50 or an RTX 3060 12 GB. Qwen4-35B-A3B is the coder of our runs. MiniCPM5 is *tested in its role*: small, exact tickets, with a review. See [small models](small.md).
- Seniors and task reviewers need a stronger model than the coders. We suggest one of about 100 billion parameters, such as a mixture-of-experts model that answers fast. *Not tested* on our own cards. If you cannot run such a model locally at all, we recommend a cloud subscription for these two roles. They send fewer requests than the coders. The [list above](#a-mix-of-hosted-and-local-models) names the hosted models that we tested in them.

## Which server

Many workers send requests at the same time. A server that is built for that, such as vLLM or SGLang, answers them side by side and does much more work per card than a server that takes one request after the other.

So if a model fits on your card with room to spare, run it in vLLM or SGLang. If the model does not fit on the card, or if the card is too old for these servers, use llama.cpp or one of the special engines below.

## Old server cards behind a newer card

A Tesla M10 is an old server card with four small graphics processors and 32 GB of memory in all. Two projects show how to use it for Qwen4-35B-A3B. [M10-llama-maxwell](https://github.com/ABagOfPotato/M10-llama-maxwell) runs the model on the M10 alone, with a patched llama.cpp. [tesla-m10-llm](https://github.com/Yafrovon/tesla-m10-llm) puts one or two M10 cards behind a main card, such as an RTX 2070 or a GTX 1080. The M10 holds the parts of the model that do not fit on the main card, so that they do not fall back to the processor.

With this, a machine of used parts can run all coders. We did not run `scratchcrew` on such a machine.

## The planner on hardware that is too small for it

A planner sends few requests and can be slow. So it can run mostly in system memory, on an old workstation with 128 to 256 GB of memory, with a model such as Mistral 5 Nano or Qwen 3.8 Flash Next. [Project Maya](https://github.com/mw00/project-maya) is made for this: it runs a model that is larger than the memory of a consumer graphics card, for example on a machine with a single card of 32 GB. The engine Strata of the project [tesla-m10-llm](https://github.com/Yafrovon/tesla-m10-llm) is another way. We did not test these models as a planner. If you have no such machine, we recommend a cloud subscription for the planner.

## What this adds up to

We believe that a machine of used parts for about 1,000 to 1,500 USD, with `scratchcrew`, can give surprisingly good results. That is a belief, not a measurement. If you build one, [tell us what you saw](README.md#add-your-results).

## What comes next

We want to test Ling 3.3 Flash as a worker when a service offers it, Muse Glimmer 1.5 30B as a coder and NVIDIA Cascade-3 30B-A3B as researcher. We also want a fair run of Mistral 5 Flash against DeepSeek V4.1 Flash as planner, on the same build and an idle machine. When we have the results, we will change this page.
