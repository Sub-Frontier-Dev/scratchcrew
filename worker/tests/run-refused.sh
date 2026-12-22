#!/usr/bin/env bash
# Tests "scratchcrew run" when the endpoint of one role refuses its workers for reasons of the account:
# the tasks of the other endpoint go on and merge, the refused task counts no try, one escalation names
# the endpoint and the answer of the server, a resume without a decision starts no job of that endpoint,
# and --endpoint-ok lets its task go on in the session of its worker. The fake model refuses the endpoint "paid" with 402 while a file exists.
# Run it from any folder: worker/tests/run-refused.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

new_repo "$dir/repo"
printf '\n[endpoints.paid]\nbase_url = "http://127.0.0.1:%s/refuse-402/v1"\napi_key_env = "FAKE_KEY"\n\n[roles.senior]\nendpoint = "paid"\n' "$port" >>"$dir/cfg/scratchcrew.toml"
cat >"$dir/plan.md" <<'EOF'
# Plan

## Conventions

Plain text files.

## Task 1: first

Role: coder, about 10 minutes.
Goal: RUN-TEST WRITE=first.txt
Check: `test -f first.txt`
Depends on: none

## Task 2: paid

Role: senior, about 10 minutes.
Goal: RUN-TEST WRITE=paid.txt
Check: `test -f paid.txt`
Depends on: none

## Task 3: later

Role: coder, about 10 minutes.
Goal: RUN-TEST WRITE=later.txt
Check: `test -f later.txt`
Depends on: Task 1
EOF
touch "$dir/log.jsonl.refuse"
run_plan() { # output file, more arguments of scratchcrew run
  local out=$1 status=0
  shift
  (cd "$dir/repo" && env "${settings[@]}" "$scratchcrew" run "$dir/plan.md" "$@") >"$out" 2>&1 || status=$?
  echo "$status"
}
log=$dir/plan.run/log.txt summary=$dir/plan.run/summary.md state=$dir/plan.run/state.json
status=$(run_plan "$dir/out1")
[ "$status" = 3 ] || fail "the run did not end with its escalation: status $status: $(tail -5 "$dir/out1")"
said='escalation: the endpoint paid refused a worker of task 2 (senior) for reasons of the account, with HTTP 402: Insufficient credits. The jobs of the roles on it wait, and the other roles go on.'
[ "$(grep -c '^escalation: ' "$summary")" = 1 ] || fail "not one escalation: $(cat "$summary")"
grep -qF "$said" "$summary" || fail "the escalation does not name the endpoint and the answer of the server: $(cat "$summary")"
grep -qF -- '- The endpoint paid refused a worker of task 2 (senior)' "$dir/out1" || fail "the end of the run does not list the refused endpoint: $(cat "$dir/out1")"
grep -q '2 of 3 tasks are merged' "$dir/out1" || fail "the tasks of the other endpoint did not merge: $(tail -5 "$dir/out1")"
refused_at=$(grep -n 'task 2: the worker ended with status 5' "$log" | cut -d: -f1)
later_at=$(grep -n 'task 3: coder worker starts' "$log" | cut -d: -f1)
[ -n "$refused_at" ] && [ -n "$later_at" ] && [ "$refused_at" -lt "$later_at" ] || fail "no worker of the other endpoint started after the refusal: $(cat "$log")"
[ "$(grep -c '"refused": 402' "$dir/log.jsonl")" = 1 ] || fail "the refused endpoint got more than one request"
jq -e '.tasks."2" | .tries == 0 and .service_waits == 1' "$state" >/dev/null || fail "the refusal counted as a try: $(jq -c '.tasks."2"' "$state")"

status=$(run_plan "$dir/out2" --resume)
[ "$status" = 3 ] || fail "a resume without a decision did not stop at the refused endpoint: status $status: $(tail -5 "$dir/out2")"
[ "$(grep -c '"refused": 402' "$dir/log.jsonl")" = 1 ] || fail "a resume without a decision tried the refused endpoint again"

rm "$dir/log.jsonl.refuse"
status=$(run_plan "$dir/out3" --resume --endpoint-ok paid)
[ "$status" = 0 ] || fail "the run did not end well after --endpoint-ok: status $status: $(tail -5 "$dir/out3")"
grep -q '3 of 3 tasks are merged' "$dir/out3" || fail "task 2 is not merged: $(tail -5 "$dir/out3")"
jq -e '.tasks."2".tries == 0 and .refused == {}' "$state" >/dev/null || fail "the task counted a try or the endpoint stayed refused: $(jq -c . "$state")"
echo "ok: a refused endpoint holds only its own jobs, counts no try, raises one escalation, and serves again after --endpoint-ok"
