# Tiny models

These models have fewer than about 10 billion parameters and can run on a processor. Our tests with them are few and small. Take this page as a first impression. Read [how sure we are](README.md#how-sure-is-this) first.

Such a model can be useful for a narrow question with one clear answer, such as "in which file is this message?". The better ones can also collect simple facts from web pages. Do not use it to research how code or a library works, to write code for a real project, or to judge the work of another model.

## LFM3-1.7B

Use it with care, as a scout. We ran it on a processor, in 4 bits.

- It makes correct tool calls in simple cases.
- It answered narrow searches in a small project, but it failed in some of the runs. It thought so long that it reached the limit of its answer before it wrote one.
- It thinks very much for such a small model, even before a simple search.
- As a helper of a planner it used up the time of the planner.

Give it one question at a time. Its makers do not recommend it for writing code with tools.

## Ling 3.0 Tiny

Ling 3.0 Tiny is a surprisingly good scout, also for simple facts from the web. We ran it at Q4 with a context window of 120,000 tokens.

It does well:

- In a test of 60 single tool calls it chose the right tool with valid arguments in all but one.
- We asked it eight simple questions, seven of them three times: facts from the web, such as the newest version of a tool or a release date, and searches in a small project. Of the 22 answers, 21 were right. The web answers nearly always named an official page.
- It found one hidden fact in a prompt of 100,000 tokens.

Watch out for:

- It does not know when to stop. We asked for a library that does not exist. The answer was right, but only after more than a hundred requests. Give it a time limit.
- A list can be incomplete without a warning. Once it named six of seven files, because its search skipped a kind of file. If you need every place, do not use it.
- The questions were simple and each had one clear answer. We did not test it with questions that need judgment, and we do not use it for code.

## If you want to use a tiny model

Use it only where a wrong answer is cheap and easy to see. Do not let it do research for a plan. A wrong detail there goes into many tasks.
