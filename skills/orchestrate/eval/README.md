# Scenario tests of the orchestrate skill

The skill in `skills/orchestrate/SKILL.md` tells the orchestrating model what to do in each situation of a run. These tests put a model into such a situation and check what it does. They run in minutes, and they start no worker, no plan and no container.

## How a test works

- The program `skill-eval` of `app` puts a stand-in named `scratchcrew` on the `PATH` of the agent. The stand-in records each call and prints the reply that the scenario gives for it. It is the same program, started under the name `scratchcrew`. No real `scratchcrew` is on that `PATH`.
- crewhand runs the agent. Its persona is the text of the skill, and it has one tool: the shell. A hook denies every other tool and records each command.
- The commands of the agent run in bwrap. The home folder and this repository are hidden from them. They see the work folder of the attempt and the folder of the stand-in, and nothing else of the user.
- Each scenario has a world: a run folder with a plan, a specification and reports, and a repository. The world has phases. A reply can move the world to the next phase, for example from an escalation to the end of the run after a decision.
- After the last turn, the checks of the scenario judge the calls and the commands. The checks of `common.toml` hold in every scenario: the agent changes no file of the repository, and it waits with `scratchcrew wait`, not with a sleep or a loop.

The tests live here, next to the skill that they test. The program lives in the crate `app/crates/skill-eval`, because all logic of the project is in `app`. Its unit tests run in CI with `cargo test`. One of them is the contract test: it prints each canned reply with the real code of `scratchcrew` for the state that the reply names, and compares. So a change of an output of `scratchcrew` breaks the test, and the scenario gets the new text.

## Run them

They need a real model, so they do not run in CI. Name the model server in the environment:

| Variable | Meaning |
|---|---|
| `SKILL_EVAL_BASE_URL` | The base URL of an OpenAI-compatible server |
| `SKILL_EVAL_KEY_ENV` | The name of the variable that holds the key |
| `SKILL_EVAL_MODEL` | The model |
| `SKILL_EVAL_WIRE` | Optional: the wire format of crewhand for the server (`endpoint.wire` of its config) |
| `SKILL_EVAL_SESSION_HEADER` | Optional: the header that carries the session id, for a server that asks for one (`endpoint.session_header`) |
| `CREWHAND_BIN` | The program crewhand. Without it, crewhand comes from the `PATH`. |

Then build and run:

```bash
cd app
cargo build
target/debug/skill-eval run --times 3 --out target/skill-eval/first
```

`--scenario NAME` runs one scenario, and you can give it more than once. `--parallel N` runs N attempts at once. `--tuning` leaves out the held-out scenarios.

Each attempt has its own folder below `--out`, with the turns, the output of crewhand, its session, the calls of the stand-in in `work/.stand-in/calls.jsonl` and the commands in `tools.jsonl`. The program prints one line for each attempt and a table at the end: the passes of each scenario, the pass rate with its 95% Wilson interval, the spoiled attempts and the tokens. `outcomes.json` holds the same.

Some attempts are spoiled: the model server failed or gave no answer, or the time ran out before the agent called `scratchcrew`. A spoiled attempt says nothing about the skill, so the rate leaves it out.

## Held-out scenarios

A scenario with `held_out = true` is never used to tune the text of the skill. Change the skill with `--tuning`, and run the held-out scenarios only to measure the result. A rule that helps only the scenarios that you tuned it on is a hint, not a rule.

## Write a scenario

A scenario is a TOML file in `scenarios`. It tests one rule of the skill. It has:

- `rule`: the rule, in one sentence.
- `turns`: the messages of the user. `{RUN}`, `{REPO}` and `{WORK}` stand for the folders of the attempt.
- `files`: more files of the world, by their path in the work folder.
- `[[reply]]`: the `call`, such as `wait` or `plan check`, the words `with` that the call holds in this order, the `phase` in which it holds, the `out` and `status` that the stand-in prints, the phase `then` after it, and the `shape`: the real state that `out` stands for. The first reply that fits wins, and the replies of `common.toml` come last.
- `[[check]]`: `called`, `not-called`, `called-in-order`, `note-says`, `report-says`, `task-says`, `untouched` or `no-command`, each with `what` it checks. `report-says` holds when the last answer of the agent to the user holds each text of `all`.

A reply with the shape `written` stands for a text that a model writes, such as the report of a worker behind `scratchcrew delegate` or the plan of `scratchcrew plan make`. The contract test has nothing to compare it with.

Write `out` by hand or leave it wrong, and run `cargo test -p scratchcrew-skill-eval`. The contract test prints the real text for the shape.
