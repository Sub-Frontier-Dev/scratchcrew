# Tuning for your models

The defaults of `scratchcrew` assume small coders, of about 15 to 35 billion parameters. Such a coder needs an exact ticket, a check, and another model that reads its change. So the defaults plan carefully and review a lot.

If your models are larger, you can turn much of this down. This page says where, and how sure we are.

## What we know and what we expect

Our full runs used Qwen4-35B-A3B as the coder, with all reviews on. That is the setup that we know. We did not measure a run with fewer reviews. So read each rule below as what we expect, and test it with your own project.

## Rules of thumb

| Your models | What you can likely turn down | Setting |
|---|---|---|
| Coders of about 100 billion parameters | Task reviews find less, because such a coder makes fewer faults. Try a run without them, and keep the final review. | `task_reviews = false` in `[review]` |
| A planner of about 1,000 billion parameters | The plan needs fewer rounds of review, and no second reviewer. | `review_rounds = 1` or `2` in `[plan]`. Leave `second_reviewer` at `false`, which is the default. |
| A small product, or a product that you run yourself | You can leave out the final review. | `final_review = false` in `[review]` |
| Models that read the source of the services they call, and a change that you test yourself | Fewer tests. The run is shorter, and a fault that only a deep test shows reaches you. | `tests = "lean"` in `[plan]` |
| Strong coders and a final review that you keep | The review of an iteration finds little that the final review does not. | `iteration_review = "never"` in `[review]` |

For the senior and the task reviewer beside small coders, we suggest a model of about 100 billion parameters, for example a mixture-of-experts model that answers fast. These two roles get many requests, and their work decides what a small coder gets back. We did not compare sizes in these two roles.

Keep at least one round of plan review with any model. The worst faults of our products were already in the plan, and a round costs little against the work of many coders on a wrong plan.

Go one step at a time. Turn one thing down, run a piece of work that you know, and read the result before you turn down the next.

## Where the settings are

[Configuration](../configuration.md#fewer-reviews-to-save-tokens) has a recipe with the settings of the plan reviews, the task reviews and the final review. Its reference of [`[plan]`](../configuration.md#plan) and [`[review]`](../configuration.md#review) describes all settings of the table. `scratchcrew status` prints what is in force.

## In the other direction

If your coders are smaller than ours, keep every review on, and give the plan more care. Such a plan needs smaller tasks, exact names and an example in each ticket. [Small models](small.md) and [tiny models](tiny.md) say what we saw.
