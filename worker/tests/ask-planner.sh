#!/usr/bin/env bash
# Tests the tool ask_planner from end to end, with a fake model server and no real model.
# It needs crewhand, git and python3. Run it from any folder: worker/tests/ask-planner.sh
#
# A coder gets task 1 of a plan. The fake model makes it call ask_planner. A planner starts,
# answers, and the answer comes back to the coder. A second task of the same plan then gets
# the answer in front of its task. The question continues the session of the planner that
# wrote the plan. If that session is gone, a new planner answers.
set -euo pipefail
here=$(dirname "$(realpath "$0")")
scratchcrew=${SCRATCHCREW_BIN:-$here/../../app/target/release/scratchcrew}
dir=$(mktemp -d)
[ -z "${KEEP:-}" ] || echo "kept: $dir"
server="" port=""
trap '[ -z "$server" ] || kill "$server"; [ -n "${KEEP:-}" ] || rm -rf "$dir"' EXIT

# shellcheck source=model.sh
. "$here/model.sh"
start_model_server "$dir/log.jsonl"
mkdir -p "$dir/cfg" "$dir/repo/src"
printf 'worker_dir = "%s"\n[llm]\nbase_url = "http://127.0.0.1:%s/v1"\napi_key_env = "FAKE_KEY"\n' "$(dirname "$here")" "$port" >"$dir/cfg/scratchcrew.toml"
echo test-token >"$dir/cfg/token"
echo 'class UserRepository { fun findActive() = listOf<String>() }' >"$dir/repo/src/UserRepository.kt"
git -C "$dir/repo" init -q
git -C "$dir/repo" add .
git -C "$dir/repo" -c user.name=test -c user.email=test@localhost commit -qm start
printf '# Goal: users\n\nA service that lists and counts users.\n' >"$dir/goal.md"

(cd "$dir/repo" && env FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" SCRATCHCREW_INDEX=0 \
  SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS="$dir/events.jsonl" "$scratchcrew" delegate planner "$dir/goal.md" >"$dir/plan.md" 2>"$dir/err") || { echo "FAIL: the planner failed" >&2; exit 1; }
grep -q '^<!-- scratchcrew-session session-' "$dir/plan.md" || { echo "FAIL: the plan does not name the session of its planner" >&2; exit 1; }

run() {
  (cd "$dir/repo" && env FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" SCRATCHCREW_INDEX=0 \
    SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_WORKTREES="$dir/worktrees" SCRATCHCREW_EVENTS="$dir/events.jsonl" "$@" "$scratchcrew" delegate coder "$dir/plan.md")
}
fail() { echo "FAIL: $1" >&2; exit 1; }

out=$(run TASK_NO=1 2>"$dir/err") || fail "the first coder failed: $(tail -3 "$dir/err")"
grep -q 'Planner said: .*Use `findActive`' <<<"$out" || fail "the coder did not get the answer"
grep -q '^## Questions to the planner' <<<"$out" || fail "the report does not list the question"
grep -q '^Plan change: Task 3' <<<"$out" || fail "the report does not show the plan change"
grep -q '^## Answer 1 (task 1, coder)' "$dir/plan.answers.md" || fail "no answer in the answers file"

# Two workers that ask at the same time get one answer after the other.
run TASK_NO=1 >/dev/null 2>"$dir/err1" & first=$!
run TASK_NO=2 >/dev/null 2>"$dir/err2" || fail "a parallel coder failed: $(tail -3 "$dir/err2")"
wait "$first" || fail "a parallel coder failed: $(tail -3 "$dir/err1")"
[ "$(grep -c '^## Answer [0-9]' "$dir/plan.answers.md")" = 3 ] || fail "parallel questions did not give answers 2 and 3"
grep -q '^## Answer 3 ' "$dir/plan.answers.md" || fail "the answers are not numbered one after the other"

# A session that is gone: a new planner answers, with the plan in front.
sed -i 's/^<!-- scratchcrew-session session-[^ ]*/<!-- scratchcrew-session session-gone/' "$dir/plan.md"
run TASK_NO=1 >/dev/null 2>"$dir/err" || fail "the coder after a lost session failed: $(tail -3 "$dir/err")"
[ "$(grep -c '^## Answer [0-9]' "$dir/plan.answers.md")" = 4 ] || fail "no answer after a lost session"

run TASK_NO=2 SCRATCHCREW_ASK=0 >/dev/null 2>"$dir/err" || fail "the second coder failed: $(tail -3 "$dir/err")"
python3 -I - "$dir/log.jsonl" <<'PY' || exit 1
import json, sys
calls = [json.loads(line) for line in open(sys.argv[1])]
planner = [c for c in calls if c["model"] == "planner"]
coders = [c for c in calls if c["model"] == "coder"]
def check(ok, what):
    if not ok:
        sys.exit(f"FAIL: {what}")
answers = [c for c in planner if "# A question of a worker" in c["user"]]
check(len(planner) == 5 and len(answers) == 4, "the planner did not write the plan and answer four times")
continued = answers[:3]
for c in continued:
    check("# Goal: users" in c["user"], "a question did not continue the session of the planner")
    check("## The plan of the whole work" not in c["user"], "a continued session got the plan again")
check(continued[-1]["messages"] > continued[0]["messages"], "the session did not keep the earlier answers")
check("## The plan of the whole work" in answers[3]["user"],
      "after a lost session, a new planner did not get the plan")
check("## Answers of the planner" in answers[3]["user"], "a new planner did not get the earlier answers")
check("## The goal of the plan" in answers[3]["user"] and "# Goal: users" in answers[3]["user"].split("## The goal of the plan")[1],
      "a new planner did not get the goal of the plan")
check("ask_planner" not in planner[0]["tools"], "the planner can ask itself")
check("ask_planner" in coders[0]["tools"], "the first coder has no ask_planner")
check("## Answers of the planner" in coders[-1]["user"], "a later task did not get the answers")
check("ask_planner" not in coders[-1]["tools"], "SCRATCHCREW_ASK=0 did not take the tool away")
PY
# The planner that answers a question is a child of the coder that asked, in the event log.
python3 -I - "$dir/events.jsonl" <<'PY' || exit 1
import json, sys
events = [json.loads(line) for line in open(sys.argv[1])]
starts = {e["id"]: e for e in events if e["event"] == "start"}
answering = [e for e in starts.values() if e["role"] == "planner" and e.get("parent")]
if not answering or any(starts[e["parent"]]["role"] != "coder" for e in answering):
    sys.exit(f"FAIL: no answering planner under a coder: {answering}")
PY
echo "ok: ask_planner works from end to end"
