---
name: worker-prompts
description: How to change the prompts, roles and skills that the workers and the orchestrator read. It covers where a rule goes, checks in place of prompt lines, the token budget, neutral words and evidence. Use before you change worker/prompts, worker/skills or skills/orchestrate.
---

# Changing worker prompts and skills

Read `docs/concepts.md` and the section "Roles and prompts" of `docs/development.md` first. They give what each role is for and how a prompt is built.

## 1. Does it belong in a prompt at all?

A prompt line asks a model to behave. A script makes the behavior sure, and it costs no tokens (see "Checks that cost no tokens" in `docs/concepts.md`). Before you add a line, ask in this order:

1. Can `scratchcrew`, a check or a hook prevent the failure? Examples are a refused tool call, a value that the harness fills in, or a field that `scratchcrew plan check` demands.
2. Can a script detect it and send it back to the same session? The report gate and the plan check work this way.
3. Only then write a prompt line.

A line for one failure of one run is a fix for the case. `.agents/skills/fixing-bugs/SKILL.md` applies to prompts too. Write the rule for the class of failures, in general words.

## 2. Keep the knowledge of test projects out

A test of `scratchcrew` gives it a specification and measures how good the result is. A prompt that knows the answer of a test project makes that measure worthless, and it helps no other project.

- No fact, example or rule whose only source is a review or a run of a test project. A rule that a senior engineer would give for any project without that run, such as the target platforms of a release or a linter for each kind of file, is fine.
- Examples come from a domain that no test project uses. The example ticket of the planning skill is an order repository of a shop.
- No history in the text that a model reads: no run number, no name of a test project, no "a run showed".
- The prompt of a test run gives the specification, the facts of the machine and the rules of the run. It gives no known fault of an earlier run, and nobody adds a checklist line, a plan change or a product change during the run. An intervention during a run fixes the harness or the machine only.
- Judge a new rule on a second specification before you call it general. A rule that helps one specification and not the other is a hint.

## 3. Find the one place for the rule

`worker/prompts/roles.toml` says which files each role reads. Put a rule into the one file that reaches exactly the roles that need it.

| File | Reaches | Put here |
|---|---|---|
| `standards.md` | the planner, the writers and the reviewers | rules for the code itself. The planner plans for them, the coder follows them and the reviewer checks them. |
| `standards-plan.md` | the planner, the senior and the reviewers | the rules for the data model and for what a check must prove. The planner puts what applies into a ticket. |
| `change.md` | coder, frontend, senior | how to change files, prove the change and choose the status of the report |
| `shared.md` | every role, also the scout on the smallest model | only rules that every role needs. Keep it short. |
| `findings.md` | every reviewer | the form of a finding |
| `review-*.md`, `final-reviewer.md` | one kind of review | what this kind of review checks and which commands it runs |
| `<role>.md` | one role | the job of the role, its method and its report form |
| `worker/skills/<name>` | the roles that `roles.toml` names | a procedure that a role needs only sometimes. A `skill:NAME` entry puts the main skill of a role into its prompt. |
| `skills/orchestrate/SKILL.md` | the orchestrator | its loop, the roles to pick and the decisions that are left to it |

Search `worker/prompts`, `worker/skills` and `skills/orchestrate` for the rule before you write it. If it exists, change it there. Two texts of one rule drift apart, and a model that reads both gets a contradiction. A rule for the orchestrator that a worker also follows lives in the worker text. The orchestrate skill then names it in one line.

## 4. Spend tokens with care

Each line goes into every request of every worker of that role. Small models follow fewer instructions, and they follow early instructions better than late ones.

- Put the job and the report form first.
- If you add a line, look for a line that the new one makes obsolete, and remove it.
- Repeat nothing that the harness or the instruction files of the target repository already say.
- Give the scout and other roles on small models the fewest rules.

## 5. Write for a small model

- Plain English as `AGENTS.md` demands: short sentences, active voice, one instruction in each sentence.
- Put the condition before the command: "If the build fails, read the log." Explain a term before you use it.
- A list in place of a sentence with three or more parts. The test `no_prompt_has_an_overlong_sentence_or_the_review_of_another_role` fails if a sentence has more than 40 words or a paragraph more than 100. That is a limit, not a goal.
- Tell a role only about its own work. A model must not have to find out where in the process it stands. If the harness knows something, such as the kind of review or the range of a change, let the harness write it into the task.
- Concrete words. Do not write "as needed", "appropriate" or "etc.". Name each thing the same way each time.
- No shouting, such as capitals or "CRITICAL". Strong words make models overdo a rule.
- Give an example with input and the expected output, in place of a long description.
- Stay neutral. Name no language, framework or build tool. Use placeholders such as `<test command>` and `<source folder>`, as `worker/skills/planning/SKILL.md` does. A prompt must work for a Lua project and for a Kotlin project.
- No history in the text that a model reads: no run numbers, no "before this change". The reason goes into the commit message.

## 6. Mechanics of the build

- `app/crates/base/src/prompts.rs` joins the files of a role. It removes HTML comments, so a comment is a note for maintainers.
- `roles.toml` refuses unknown keys. A new key needs a change in `prompts.rs`.
- The skills of the roles live in `worker/skills` only. The skills in `.agents/skills` are for people and agents who change `scratchcrew`.
- Text that code sends to a model lives in `worker/prompts` too: a review task, a correction round, a note to a stopped worker. `scratchcrew` reads the file and fills its placeholders, as `app/crates/worker/src/review_task.rs` does. A prompt sentence in a Rust string or a shell `printf` escapes the checks of the build. A search for a rule in `worker/prompts` misses it too. Two copies of a prompt drift apart as two copies of a rule do.
- A format that code reads back from the answer, such as the columns of a table, comes from a constant in `app`. A placeholder fills it into the prompt, as `{COLUMNS}` and `{MEASURES}` are filled. Do not write such a format out by hand in the prompt. A number that the code decides, such as the count of rounds, comes in the same way. Where no placeholder exists yet, change the code and the prompt in one commit.
- Text that `scratchcrew` adds to a prompt, such as findings or a note, follows section 5 too.
- To see what reaches a model, run a script of `worker/tests` with the fake model. `worker/tests/fake_model.py` logs each request.

## 7. Finish the change

- Read the whole prompt of each role that your change reaches, from top to bottom: the files that `roles.toml` lists for it, in that order, and `helpers.md`. One file can look right while two files contradict each other. Ask for each line:
  - Does it apply to this role?
  - Can the role do it, with its tools and its rights?
  - Does another line say something else?
  - Does a cited rule number, section or file still exist, and does it say what the line claims?
- Update the table in `docs/development.md` that says which file reaches which role.
- If a role changes, update the role tables in `docs/concepts.md` and `skills/orchestrate/SKILL.md` too.
- After a change of `skills/orchestrate/SKILL.md`, run its scenario tests, as `skills/orchestrate/eval/README.md` says. While you tune the text, leave out the held-out scenarios with `--tuning`. Run them once at the end.
- Give the reason in the commit message. Say whether it rests on a source that you can link, on a test that you ran, or on your judgment.
- Name what you expect to improve: the quality of the result, the tokens, or the load on the orchestrator. Name how a run will show it. Do not claim an effect before a run shows it.
