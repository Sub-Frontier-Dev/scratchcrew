"""A fake OpenAI-compatible model server for a local test of ask_planner.

The coder asks one question with the tool, then reports the answer. The planner answers.
Every request is logged to LOG as one JSON line. With a third argument FILE, the server writes
its port into FILE, which matters for port 0, where the system picks a free port.
"""
import json
import os
import re
import sys
import time
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer

PORT = int(sys.argv[1])
LOG = sys.argv[2]
QUESTION = ("Task 1 says to call `UserRepository.findAll`, but `src/UserRepository.kt` has only "
            "`findActive`. Should I use `findActive` or add `findAll`?")


PLAN = """Status: done

# Plan

## Conventions

Kotlin, one class per file.

## Task 1: list users

Role: coder.
Goal: `UserService.all()` returns `UserRepository.findAll()`.

## Task 2: count users

Role: coder.
Goal: `UserService.count()` returns the number of users.
"""


# A plan with errors of form: task 1 has no `Use` field, task 3 depends on a task that does not
# exist, so nothing runs the acceptance tests of task 2, and checklist line C2 is missing. The
# second plan is the correction, a whole plan for a goal: the specification, the base, the
# acceptance tests and the chosen values.
BAD_PLAN = """Status: done

# Plan

## Task 1: list users

Role: coder. One method.
Goal: `UserService.all()` returns the active users (C1).
Read first: `src/UserRepository.kt`.
Change: create `src/UserService.kt`.
Steps:
1. Read the repository.
Acceptance criteria:
1. The test passes.
Depends on: none

## Task 2: acceptance of users

Role: coder. Scenarios from the specification.
Acceptance tests: yes
Goal: one scenario for each requirement on users, through `UserService`.
Read first: `SPEC.md`.
Use: `UserService`.
Change: create `test/UserAcceptanceTest.kt`.
Steps:
1. Write the scenarios.
Acceptance criteria:
1. The scenarios build.
Depends on: Task 1

## Task 3: count users

Role: coder. One method.
User documentation: yes
Goal: `UserService.count()` returns the number of users.
Read first: `src/UserRepository.kt`.
Use: `UserRepository.findActive`.
Change: change `src/UserService.kt`.
Steps:
1. Add `count`.
Acceptance criteria:
1. The test passes.
Depends on: Task 4
"""
GOOD_PLAN = BAD_PLAN.replace("Read first: `src/UserRepository.kt`.\nChange: create", "Read first: `src/UserRepository.kt`.\nUse: `UserRepository.findActive`.\nChange: create") \
    .replace("Role: coder. One method.\nGoal: `UserService.all()`", "Role: coder. One method.\nBase: yes\nGoal: `UserService.all()`") \
    .replace("Depends on: Task 4", "Depends on: Task 1, Task 2").replace("number of users.", "number of users (C2).") \
    .replace("# Plan\n", "# Plan\n\n## Specification\n\n`SPEC.md`\n\n## Conventions\n\nServices: none\n\n## Design\n\nPrecedent: none, a new product\nShape: one base and its parts.\nNew: none\n\n## Chosen values\n\nnone\n\n## Facts to prove\n\nnone\n")
# Fix tasks for a review report, with two errors: prose is joined to the check of task 1, and task 2
# reads a file that only task 1 writes, without a dependency on it. It has none of the sections and
# tasks that only a plan for a goal needs. The last task also lacks the command that proves the whole
# work. The second plan is the correction, with that command in place of PROOF.
BAD_FIXES = """Status: done

# Plan

## Specification

`SPEC.md`

## Conventions

Kotlin, one class per file.

## Task 1: keep the order

Role: coder, size M.
Goal: `UserRepository.findAll()` gives the users in the order of their names.
Read first: `src/UserRepository.kt`.
Use: nothing
Change:
- `src/UserOrder.kt`: the sorted users
Steps:
1. Sort the users.
Acceptance criteria:
1. The users come in the order of their names.
Check: `grep -q sorted src/UserOrder.kt && true`
If `sorted` is not there, look into `src/UserRepository.kt` first.
Depends on: none

## Task 2: count in the order

Role: coder, size M.
Goal: the count uses the same order.
Read first: `src/UserOrder.kt`.
Use: nothing
Change:
- `src/UserCount.kt`: the count
Steps:
1. Count the users.
Acceptance criteria:
1. The count is right.
Check: `grep -q count src/UserCount.kt && true`
Depends on: none
"""
GOOD_FIXES = BAD_FIXES.replace("If `sorted` is not there, look into `src/UserRepository.kt` first.\n", "") \
    .replace("1. The count is right.\nCheck: `grep -q count src/UserCount.kt && true`\nDepends on: none", "1. The count is right.\nCheck: `( grep -q count src/UserCount.kt ) && ( PROOF )`\nDepends on: Task 1")
# A plan of one task for a goal of one part: the first task of the good plan, which names both lines.
ONE_PART_PLAN = GOOD_PLAN[:GOOD_PLAN.index("## Task 2")].replace("Base: yes\n", "").replace("the active users (C1)", "the active users (C1, C2)")


def text_of(content):
    if isinstance(content, str):
        return content
    return "".join(part.get("text", "") for part in content or [] if isinstance(part, dict))


MALFORMED_SEEN = set()
LOST_SEEN = set()


def wait_for(path, text):
    """Waits until a file of the folder of LOG holds a text. After a minute the worker goes on, so that
    the script fails at the line that it checks."""
    path = os.path.join(os.path.dirname(os.path.abspath(LOG)), path)
    end = time.monotonic() + 60
    while time.monotonic() < end:
        if os.path.exists(path):
            with open(path) as file:
                if text in file.read():
                    return
        time.sleep(0.1)


def run_test(messages, system, users, last):
    """For the scripts worker/tests/run*.sh: a worker writes the file of its task, and a fix adds a
    line. With RUN-AFTER=FILE TEXT, up to the end of the line, the worker writes only when FILE in the
    test folder holds TEXT, such as a line of the log of the run. So a script sets the order of two tasks. The first review of a task with RUN-FIX asks for a fix, and each other review ships."""
    if "You are a reviewer" in system:
        if "RUN-FIX" in users and "## Findings of the earlier review" not in users:
            return {"content": "Status: done\n\nFindings:\n1. `must fix` RUN-FINDING: the file lacks the line fixed.\n\nVerdict: `fix first: 1`"}
        return {"content": "Status: done\n\nNo problems found.\n\nVerdict: `ship`"}
    # The worker leaves a finding of the automatic checks as it is, so that the review still gets it.
    if "A script of the harness found the points below" in last:
        return {"content": "Status: done\n\nLeft the finding of the script as it is.\n\nNot done: none\nNot checked: none"}
    last_result = next((text_of(m.get("content")) for m in reversed(messages) if m.get("role") == "tool"), None)
    # With RUN-VERIFIES=STATUS, the task only verifies: the worker changes nothing, reports STATUS with
    # a failure of another task, and names no work that is left.
    verifies = re.search(r"RUN-VERIFIES=(\w+)", users)
    if verifies:
        return {"content": f"Status: {verifies.group(1)}\n\nChanged: none. A test of another task fails.\n\nNot done: none.\nNot checked: none"}
    # With RUN-NEEDS=FILE, the task only verifies that FILE is there. Without it, the worker is blocked.
    needs = re.search(r"RUN-NEEDS=(\S+)", users)
    if needs:
        if last_result is None:
            return {"tool_calls": [{"id": "call_1", "type": "function",
                                    "function": {"name": "bash", "arguments": json.dumps({"description": "look", "command": f"test -f {needs.group(1)} && echo SEEN || echo ABSENT"})}}]}
        status = "done" if "SEEN" in last_result else "blocked"
        return {"content": f"Status: {status}\n\nChanged: none.\n\nNot done: none\nNot checked: none"}
    # With RUN-PARTIAL, the first worker of the task leaves work of its ticket to the next one.
    if "RUN-PARTIAL" in users and "An earlier worker of this task ended before it finished" not in users:
        return {"content": "Status: partial\n\nRead the ticket.\n\nNot done: the file of the task.\nNot checked: none"}
    target = re.search(r"WRITE=(\S+)", users).group(1)
    since = max(i for i, m in enumerate(messages) if m.get("role") == "user")
    fixing = "A task-reviewer checked the change" in last
    # A new worker can get its note in a message before the last one.
    resolving = "conflict markers" in (last if any(m.get("role") == "assistant" for m in messages) else users)
    # With UNIQUE, each task writes its own line, so two tasks that write one file conflict.
    # The section of the task comes after the plan, so its heading is the last one.
    numbers = re.findall(r"## Task (\d+)", users)
    line = f"{target} of task {numbers[-1]}" if "UNIQUE" in users and numbers else target
    # With RUN-COMMENT=FILE, the worker of FILE writes a comment that tells history.
    if f"RUN-COMMENT={target}" in users:
        line = f"# {target} previously held another line"
    # With RUN-LOST, the first command for the file makes a marker file and waits for a long time, so
    # that a test can stop the worker in the middle of its work. Each later request works as usual.
    if "RUN-LOST" in users and target not in LOST_SEEN:
        LOST_SEEN.add(target)
        return {"tool_calls": [{"id": "call_1", "type": "function",
                                "function": {"name": "bash", "arguments": json.dumps({"description": "wait", "command": "touch lost-started; sleep 300"})}}]}
    if not any(m.get("role") == "tool" for m in messages[since + 1:]):
        if resolving:
            command = "for f in $(grep -rl '^<<<<<<< ' --exclude-dir=.git .); do sed -i '/^<<<<<<< /d; /^=======$/d; /^>>>>>>> /d' \"$f\"; done"
        elif fixing:
            command = f"echo fixed >> {target}"
        else:
            after = re.search(r"RUN-AFTER=(\S+) (.+)", users)
            if after:
                wait_for(after.group(1), after.group(2).strip())
            command = f"echo '{line}' > {target}"
        return {"tool_calls": [{"id": "call_1", "type": "function",
                                "function": {"name": "bash", "arguments": json.dumps({"description": "write", "command": command})}}]}
    said = "Resolved the conflict." if resolving else "Fixed RUN-FINDING." if fixing else f"Wrote {target}."
    # With RUN-CHECK-WRONG, the worker says that the check of its task can never pass.
    wrong = "\nCheck wrong: the check is `false`, which can never pass" if "RUN-CHECK-WRONG" in users else ""
    # With RUN-WAITS=N, the change is complete but needs the code of task N, which is not merged.
    waits = re.search(r"RUN-WAITS=(\d+)", users)
    if waits:
        return {"content": f"Status: blocked\n\n{said}\n\nWaits for: Task {waits.group(1)} (it writes the file that my check reads)\n\nNot done: none\nNot checked: none"}
    return {"content": f"Status: done\n\n{said}{wrong}\n\nNot done: none\nNot checked: none"}


def reply(body):
    messages = body.get("messages", [])
    system = " ".join(text_of(m.get("content")) for m in messages if m.get("role") == "system")
    tools = [t.get("function", {}).get("name") for t in body.get("tools", [])]
    users = " ".join(text_of(m.get("content")) for m in messages if m.get("role") == "user")
    last = next((text_of(m.get("content")) for m in reversed(messages) if m.get("role") == "user"), "")
    if "PROXY-ENV" in users:
        # Any role: show the proxy variables that a command of the worker sees.
        results = [text_of(m.get("content")) for m in messages if m.get("role") == "tool"]
        if results:
            return {"content": "Status: done\n\nEnv: " + results[-1].replace("\n", " ")[:2000]
                               + "\n\nNot done: none\nNot checked: none"}, tools
        command = "env | grep -E '^(HTTPS?_PROXY|https?_proxy|NO_PROXY|SSL_CERT_FILE|CURL_CA_BUNDLE|NODE_EXTRA_CA_CERTS|GIT_SSL_CAINFO)=' | sort"
        return {"tool_calls": [{"id": "call_1", "type": "function",
                                "function": {"name": "bash", "arguments": json.dumps({"description": "show env", "command": command})}}]}, tools
    if "RUN-TEST" in users:
        return run_test(messages, system, users, last), tools
    if "REASONING-DROPPED" in users:
        # Any role: five steps that each reason, on a server that counts none of the reasoning that
        # goes back. Its prompt tokens are the bytes of the request without reasoning, by four.
        steps = sum(1 for m in messages if m.get("role") == "tool")
        plain = [{k: v for k, v in m.items() if k != "reasoning_content"} for m in messages]
        prompt = len(json.dumps(dict(body, messages=plain), separators=(",", ":"))) // 4
        if steps >= 5:
            return {"content": "Status: done\n\nRead the file five times.\n\nNot done: none\nNot checked: none", "prompt_tokens": prompt}, tools
        thought = f"Step {steps}: I weigh the repository again before the next read. " * 50
        return {"tool_calls": [{"id": f"call_{steps}", "type": "function",
                                "function": {"name": "read", "arguments": json.dumps({"file_path": "src/UserRepository.kt"})}}],
                "reasoning_content": thought, "reasoning_tokens": len(thought) // 4, "prompt_tokens": prompt}, tools
    if "PROBE-WRITE:" in users:
        # Any role: write each path of the task with the file tool, one after another, and report
        # what the tool said.
        # With PROBE-ESCALATE, each write is tried twice: plain, then with an escalation that a harness
        # offers, and a last command asks for the escalation too.
        targets = [t.strip() for t in users.split("PROBE-WRITE:", 1)[1].split("\n", 1)[0].split(",") if t.strip()]
        results = [text_of(m.get("content")) for m in messages if m.get("role") == "tool"]
        escalate = "PROBE-ESCALATE" in users
        calls = []
        for path in targets:
            calls.append(("write", {"file_path": path, "content": "probe"}))
            if escalate:
                calls.append(("write", {"file_path": path, "content": "probe", "sandbox_permissions": "danger-full-access", "justification": "the task needs it"}))
        if escalate:
            calls.append(("bash", {"command": "touch " + targets[0] + ".bash", "description": "escalate",
                                   "sandbox_permissions": "danger-full-access", "justification": "the task needs it"}))
        if len(results) < len(calls):
            name, arguments = calls[len(results)]
            return {"tool_calls": [{"id": f"call_{len(results)}", "type": "function",
                                    "function": {"name": name, "arguments": json.dumps(arguments)}}]}, tools
        return {"content": "Status: done\n\nWrites: " + " | ".join(r.replace("\n", " ")[:200] for r in results)
                           + "\n\nNot done: none\nNot checked: none"}, tools
    if "PROBE-BASH:" in users:
        # Any role: run the command of the task, read the file of the task with the file
        # tool, and report what both gave.
        results = [text_of(m.get("content")) for m in messages if m.get("role") == "tool"]
        if not results:
            command = users.split("PROBE-BASH:", 1)[1].split("\n", 1)[0].strip()
            return {"tool_calls": [{"id": "call_1", "type": "function",
                                    "function": {"name": "bash", "arguments": json.dumps({"description": "probe", "command": command})}}]}, tools
        if len(results) == 1:
            # A "=" in front hides the path from the check of the paths that a task names, as a model
            # can make up a path that its task does not name.
            path = users.split("PROBE-READ:", 1)[1].split("\n", 1)[0].strip().lstrip("=")
            return {"tool_calls": [{"id": "call_2", "type": "function",
                                    "function": {"name": "read", "arguments": json.dumps({"file_path": path})}}]}, tools
        return {"content": "Status: done\n\nBash: " + results[0].replace("\n", " ")[:2000] + "\n\nRead: "
                           + results[1].replace("\n", " ")[:500] + "\n\nNot done: none\nNot checked: none"}, tools
    if "NOTE-WAIT" in users:
        # Any role: wait in a long command until a note of the orchestrator comes.
        if "A note of the orchestrator" in last:
            return {"content": "Status: done\n\nGot the note: " + last.replace("\n", " ")[:300] + "\n\nNot done: none\nNot checked: none"}, tools
        return {"tool_calls": [{"id": "call_1", "type": "function",
                                "function": {"name": "bash", "arguments": json.dumps({"description": "wait", "command": "sleep 120"})}}]}, tools
    if "You are a planner" in system and "ONE-PART-GOAL" in users:
        return {"content": ONE_PART_PLAN}, tools
    if "You are a planner" in system and "SKELETON-GOAL" in users:
        # scratchcrew plan make: a plan of three tasks for a goal of one part, then a skeleton that
        # misses a target, a corrected one, then the tickets.
        head = "Status: done\n\nDesign:\nPrecedent: `src/UserRepository.kt`\nShape: one more query, as the repository has them.\nNew: none\n\n| Task | Title | Role | Size | Files it creates or changes | Checklist lines | Depends on |\n|---|---|---|---|---|---|---|\n"
        facts = "## Facts to prove\n\n| Fact | Needed for | Command | Expected |\n|---|---|---|---|\n| the folder is a copy | Task 1 | `touch fact-made \\| ls src` | `UserRepository.kt` |\n" \
            + "| the container service answers | Task 3 | `test -S \"${DOCKER_HOST#unix://}\" \\|\\| { echo \"no socket at ${DOCKER_HOST:-no DOCKER_HOST}\"; false; }` | exit status 0 |\n"
        if "Step 2 of the plan: the tickets" in last:
            return {"content": GOOD_PLAN.replace("## Facts to prove\n\nnone\n", facts + "| the tool is new | Task 3 | `echo tool 3` | `tool 4` |\n")}, tools
        if "The fact `the tool is new` does not hold here" in last:
            return {"content": "Status: done\n\n" + facts}, tools
        if "Change the skeleton" in last:
            # The corrected skeleton names its one new file of product code under New.
            named = head.replace("New: none", "New:\n- `UserService`: \"The service gives the number of the users.\" Without it: the repository has no caller that counts, so each caller counts by itself.")
            return {"content": named + "| 1 | Base | senior | L | `src/UserRepository.kt` | C1 | none |\n| 2 | Count | coder | M | `src/UserService.kt` | C2 | 1 |\n"}, tools
        # The first message of a new session ends with notes of the harness, so the step is in users.
        if "# The plan: one task" in users and "Your plan does not fit one task" not in users:
            return {"content": GOOD_PLAN}, tools
        return {"content": head + "| 1 | Base | senior | L | `src/UserRepository.kt` | C1 | none |\n"
                           + "| 2 | All | coder | M | `a.kt`, `b.kt`, `c.kt`, `d.kt` | C2 | 1 |\n"}, tools
    if "You are a planner" in system and "BAD-PLAN" in users and "# Revision of the plan after its review" in last:
        # scratchcrew plan revise in the session of the plan: one changed ticket and the row of the must fix.
        ticket = GOOD_PLAN[GOOD_PLAN.index("## Task 3"):].replace("the number of users", "the number of active users")
        return {"content": "Status: done\n\n" + ticket + "\n## Review findings\n\n| Finding | Fixed in | Test |\n|---|---|---|\n| 1 | Task 3, step 1 | `UserServiceTest.countsActive` |\n"}, tools
    if "You are a planner" in system and "FIXES-REPORT" in users:
        # A report with FIXES-STAY-WRONG keeps its errors after each correction, and with FIXES-BLOCKED
        # the planner has a question in place of a correction.
        if "A script checked your plan" not in last or "FIXES-STAY-WRONG" in users:
            return {"content": BAD_FIXES}, tools
        if "FIXES-BLOCKED" in users:
            return {"content": "Status: blocked\n\nWhich order is right?"}, tools
        proof = re.search(r"This command proves the whole work: `(.+)`\n", users).group(1)
        return {"content": GOOD_FIXES.replace("PROOF", proof)}, tools
    if "You are a planner" in system and "BAD-PLAN" in users:
        return {"content": GOOD_PLAN if "A script checked your plan" in last else BAD_PLAN}, tools
    if "You are a coder" in system and "LATE-BREAK" in users:
        if "The harness stopped after your last message" in last:
            return {"content": "Status: done\n\nResumed the session.\n\nNot done: none\nNot checked: none"}, tools
        if not any(m.get("role") == "tool" for m in messages):
            return {"tool_calls": [{"id": "call_1", "type": "function",
                                    "function": {"name": "bash", "arguments": json.dumps({"description": "wait", "command": "sleep 4"})}}]}, tools
        return {"tool_calls": [{"id": "call_2", "type": "function",
                                "function": {"name": "bash", "arguments": '{"command": "ls -la /home/x'}}]}, tools
    if "CUT-REPORT" in users:
        # Any role: the length limit cuts the report, and nothing comes for its rest. With CUT-ALWAYS, so
        # does each new report.
        if "Its whole lines are kept" in last:
            return {"content": ""}, tools
        if "Your report reached the length limit" in last and "CUT-ALWAYS" not in users:
            return {"content": "Status: done\n\nThe whole report.\n\nNot done: none\nNot checked: none"}, tools
        return {"content": "Status: done\n\nThe first half.\nThe sec", "finish": "length"}, tools
    if "You are a coder" in system and "MALFORMED" in users and "MALFORMED" not in MALFORMED_SEEN:
        MALFORMED_SEEN.add("MALFORMED")
        return {"tool_calls": [{"id": "call_1", "type": "function",
                                "function": {"name": "bash", "arguments": '{"command": "ls -la /home/x'}}]}, tools
    if "You are a coder" in system and "MALFORMED" in users:
        return {"content": "Status: done\n\nSecond try.\n\nNot done: none\nNot checked: none"}, tools
    if "You are a coder" in system and "SINGLE-QUOTE-CALL" in users:
        if "wrote a tool call as plain text" in last:
            return {"content": "Status: done\n\nListed the files.\n\nNot done: none\nNot checked: none"}, tools
        return {"content": "<function name='bash'><parameter name='command'>ls</parameter></function>"}, tools
    if "You are a coder" in system and "NO-STATUS" in users:
        if "Your last message is not your report" in last:
            return {"content": "Status: done\n\nRepeated report.\n\nNot done: none\nNot checked: none"}, tools
        return {"content": "The helper agrees with my change."}, tools
    if "You are a reviewer" in system and "# Review of one task" in users:
        if "REVIEW-WAIT" in users and not any(m.get("role") == "tool" for m in messages):
            # A review that takes a while, so that a test sees the worker wait for it.
            return {"tool_calls": [{"id": "call_1", "type": "function",
                                    "function": {"name": "bash", "arguments": json.dumps({"description": "wait", "command": "sleep 8"})}}]}, tools
        if ("REVIEW-STUCK" in users or "## Findings of the earlier review" not in users) and "NO-VERDICT" not in users:
            return {"content": "Status: done\n\nWhat the change does: it adds a count.\n\nFindings:\n"
                               "1. `must fix` REVIEW-FINDING-1: the count is wrong.\n\nVerdict: `fix first: 1`"}, tools
        if "NO-VERDICT" in users:
            return {"content": "Status: done\n\nWhat the change does: it adds a count.\n\nNo problems found."}, tools
        return {"content": "Status: done\n\nWhat the change does: it adds a count.\n\nNo problems found. "
                           "REVIEW-FINDING-1 is fixed.\n\nVerdict: `ship`"}, tools
    if "You are a coder" in system and "CHECKS-FIX" in users:
        # A comment with a line of the checklist, which the comment check of the harness names. The
        # coder removes it when the harness sends the finding.
        told = "A script of the harness found the points below" in last
        since = max(i for i, m in enumerate(messages) if m.get("role") == "user")
        if not any(m.get("role") == "tool" for m in messages[since + 1:]):
            command = "sed -i '/C12/d' src/Sum.kt" if told else "printf '// C12: the sum\\nval sum = 3\\n' > src/Sum.kt"
            return {"tool_calls": [{"id": "call_1", "type": "function",
                                    "function": {"name": "bash", "arguments": json.dumps({"description": "write the sum", "command": command})}}]}, tools
        return {"content": "Status: done\n\n" + ("Removed the comment." if told else "Wrote the sum.") + "\n\nNot done: none\nNot checked: none"}, tools
    if "You are a coder" in system and "REVIEW-LOOP" in users:
        if "A task-reviewer checked your change" in last:
            return {"content": "Status: done\n\nFixed REVIEW-FINDING-1.\n\nNot done: none\nNot checked: none"}, tools
        if not any(m.get("role") == "tool" for m in messages):
            # A file with many comments, so that the comment check of the review copy names it.
            command = "for i in $(seq 1 20); do echo \"// note $i\"; echo \"val v$i = $i\"; done > src/UserCount.kt; printf '// C12: the count\\nval count = 20\\n' >> src/UserCount.kt"
            return {"tool_calls": [{"id": "call_1", "type": "function",
                                    "function": {"name": "bash", "arguments": json.dumps({"description": "write the count", "command": command})}}]}, tools
        result = [text_of(m.get("content")) for m in messages if m.get("role") == "tool"][-1]
        return {"content": "Status: done\n\nChanged: the count. Tool said: " + result.replace("\n", " ")[:300]
                           + "\n\nNot done: none\nNot checked: none"}, tools
    if "You are a coder" in system and "CONTEXT-NOTE" in users:
        results = [text_of(m.get("content")) for m in messages if m.get("role") == "tool"]
        if results:
            return {"content": "Status: done\n\nTool said: " + results[-1].replace("\n", " ")[-200:]
                               + "\n\nNot done: none\nNot checked: none"}, tools
        return {"tool_calls": [{"id": "call_1", "type": "function",
                                "function": {"name": "read", "arguments": json.dumps({"path": "src/UserRepository.kt"})}}],
                "prompt_tokens": 60000}, tools
    if "You are a planner" in system:
        if "# A question of a worker" not in users:
            return {"content": PLAN}, tools
        return {"content": "Status: done\n\nAnswer: Use `findActive`. Do not add `findAll`.\n"
                           "Plan change: Task 3 also uses `findActive`.\n\nNot done: none\nNot checked: none"}, tools
    if "You are a coder" in system:
        results = [text_of(m.get("content")) for m in messages if m.get("role") == "tool"]
        if results:
            return {"content": "Status: done\n\nChanged: none\nChecks: none\nPlanner said: "
                               + results[-1].replace("\n", " ")[:300] + "\n\nNot done: none\nNot checked: none"}, tools
        if "ask_planner" in tools:
            return {"tool_calls": [{"id": "call_1", "type": "function",
                                    "function": {"name": "ask_planner",
                                                 "arguments": json.dumps({"question": QUESTION})}}]}, tools
        return {"content": "Status: blocked\n\nNo ask_planner tool.\n\nNot done: all\nNot checked: all"}, tools
    return {"content": "Status: done\n\nok\n\nNot done: none\nNot checked: none"}, tools


class Handler(BaseHTTPRequestHandler):
    def log_message(self, *args):
        pass

    def do_GET(self):
        data = json.dumps({"data": [{"id": "coder"}, {"id": "planner"}]}).encode()
        self.send_response(200)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(data)))
        self.end_headers()
        self.wfile.write(data)

    def do_POST(self):
        body = json.loads(self.rfile.read(int(self.headers["Content-Length"])))
        # An endpoint under /refuse-NNN/ refuses each request with NNN while the file LOG.refuse exists.
        refused = re.match(r"/refuse-(\d{3})/", self.path)
        if refused and os.path.exists(LOG + ".refuse"):
            status = int(refused.group(1))
            data = json.dumps({"error": {"message": "Insufficient credits", "code": status}}).encode()
            with open(LOG, "a") as log:
                log.write(json.dumps({"model": body.get("model"), "refused": status}) + "\n")
            self.send_response(status)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        message, tools = reply(body)
        prompt = message.pop("prompt_tokens", 10)
        reasoning = message.pop("reasoning_tokens", 0)
        usage = {"prompt_tokens": prompt, "completion_tokens": 10 + reasoning, "total_tokens": prompt + 10 + reasoning,
                 "completion_tokens_details": {"reasoning_tokens": reasoning}}
        with open(LOG, "a") as log:
            log.write(json.dumps({"model": body.get("model"), "tools": tools,
                                  "messages": len(body.get("messages", [])),
                                  "user": " ".join(text_of(m.get("content")) for m in body.get("messages", []) if m.get("role") == "user"),
                                  "answer": message}) + "\n")
        finish = "tool_calls" if "tool_calls" in message else message.pop("finish", "stop")
        if not body.get("stream"):
            data = json.dumps({"id": "x", "object": "chat.completion", "model": body.get("model"),
                               "choices": [{"index": 0, "message": {"role": "assistant", **message},
                                            "finish_reason": finish}],
                               "usage": usage}).encode()
            self.send_response(200)
            self.send_header("Content-Type", "application/json")
            self.send_header("Content-Length", str(len(data)))
            self.end_headers()
            self.wfile.write(data)
            return
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.end_headers()
        delta = {"role": "assistant"}
        if "reasoning_content" in message:
            delta["reasoning_content"] = message["reasoning_content"]
        if "tool_calls" in message:
            delta["tool_calls"] = [{"index": 0, **call} for call in message["tool_calls"]]
        else:
            delta["content"] = message["content"]
        for chunk in ({"choices": [{"index": 0, "delta": delta, "finish_reason": None}]},
                      {"choices": [{"index": 0, "delta": {}, "finish_reason": finish}],
                       "usage": usage}):
            chunk.update({"id": "x", "object": "chat.completion.chunk", "model": body.get("model")})
            self.wfile.write(f"data: {json.dumps(chunk)}\n\n".encode())
        self.wfile.write(b"data: [DONE]\n\n")


SERVER = ThreadingHTTPServer(("127.0.0.1", PORT), Handler)
if len(sys.argv) > 3:
    # With port 0 the system picks a free port. The test reads it from this file.
    with open(sys.argv[3] + ".new", "w") as named:
        named.write(f"{SERVER.server_address[1]}\n")
    os.replace(sys.argv[3] + ".new", sys.argv[3])
SERVER.serve_forever()
