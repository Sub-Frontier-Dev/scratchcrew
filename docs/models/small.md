# Small models

These models have about 15 to 35 billion parameters in total. Only a part of them is active for each token, so they are fast. One or two graphics cards can hold them, some of them in 4 bits. Read [how sure we are](README.md#how-sure-is-this) first.

## Qwen4-35B-A3B

Qwen4-35B-A3B is a good coder for exact tickets, if another model reviews its work. It is also a good researcher. This is the small model that we know best: it wrote most of the code of our full runs. We used hosted versions, and our own server.

It does well:

- It follows a ticket with exact names and signatures, and it uses tools without trouble. Only one or two in a hundred calls had an error.
- A bit more than half of its tasks passed the first review. Most of the others passed after one round of fixes.
- If it has a way to ask, it asks good questions when the plan does not fit the code.
- It finds facts with the code index and the web. In our research test it was right in more than three of four facts.
- A low level of effort was enough for most exact tickets. With the high level it solved a few more of our hardest ones and wrote only a little more. These were too few tries to be sure, but the high level is worth a test.
- On our fixed tickets for single workers it solved about three of four alone, without a review. It also solved the tickets that need a library newer than its knowledge, because it looked the library up.
- As a reviewer of single tasks it found faults that the same model made as a coder. It sent back about two of three wrong results, and about three of four after we named more rare cases in its rules. Most of its findings on right results were real gaps in the tests.
- Once it built a whole small service alone from a finished plan. The result was about as good as that of a larger model alone, and a little weaker than that of a team.

Watch out for:

- Its tests often do not prove enough. They pass, but they also pass if the code is wrong. This was a common reason for a fix.
- Almost all of its wrong results are nearly right: one rare case is missing, and the report says that the work is done.
- One review does not always give the same answer. The same wrong result passed in one review and went back in the next.
- It does not design well. Without a planned data model it put everything into one table.
- It loses much time with faults of the environment, such as containers or the network. Give such tasks to a stronger model.
- It follows a wrong ticket.

## MiniCPM5-15B-A2.5B

MiniCPM5-15B-A2.5B is a coder for small, exact tickets, if a stronger model plans and reviews. It is weak as a researcher. As a coder it had a context window of about 120,000 tokens and ran in two sizes: Q3 and Q6. Each ticket had one try, so read the numbers as a direction.

It does well:

- It finishes a ticket that gives exact names, signatures, rules and an example. It reads the project, writes code and tests, runs them and reports.
- In Q6 it solved five of our nine fixed tickets with all hidden tests, alone and without a review. Two of the other four were nearly right. Among the solved ones are tickets with rules for dates and times, and one with parallel access from several threads.
- It can look things up in a library. Three tickets need a library newer than its knowledge: it solved two, and missed one rare case in the third.

Watch out for:

- Q3 solved only two of six tickets. Q6 solved three of the same six, and wrote about a quarter less text for them. It solved two that Q3 failed, and failed one that Q3 solved. So Q6 looks better, but one try each cannot prove it. We still advise the largest size that your hardware can run well. We did not test the sizes between Q3 and Q6 on these tickets.
- Many special cases in one ticket, or one change through many files, were too much for it in both sizes. Examples are a small parser with quotes, comments and exact errors, and a new kind of event that each part of the program must handle. Split such a ticket, or give it to a stronger model.
- Its wrong results are often nearly right, and it reports them as done. Always turn the reviews on.
- It sometimes invents the name of a tool, or writes a call as plain text. If it calls a tool that does not exist, crewhand, the harness of the workers, answers with an error. If it writes a call as plain text, `scratchcrew` asks again with the right names, which helped in our test.
- As a researcher, in 4 bits and in full precision, it got about half of the facts right. It wandered: some answers needed several times as many steps as those of a model with 35 billion parameters. Do not let it do research for a plan.

We did not test it with loosely described work, where it must find the design itself. It failed some exact tickets, so we advise against such work.

Thinking was on for all of these tickets. The model has no levels of effort, only on and off.

## Inkling 2 Mini

Inkling 2 Mini is a fast and good researcher. It got as many facts right as Qwen4-35B-A3B, in less time. At a low level of effort it was clearly worse.

It also planned and reviewed a tiny task in most of our tries. That says nothing about a real plan.
