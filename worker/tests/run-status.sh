#!/usr/bin/env bash
# Tests who acts after a worker that did not finish: the orchestrator at once if its report names
# no work that is left, and a new worker if it names work of the ticket.
# Run it from any folder: worker/tests/run-status.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

# run_goal NAME GOAL: runs a plan of one task with GOAL, and sets status, out and log.
run_goal() {
  new_repo "$dir/repo-$1"
  cat >"$dir/$1.md" <<EOF
# Plan

## Task 1: only task

Role: senior, size S.
Goal: RUN-TEST $2
Check: \`test -f out.txt\`
Depends on: none
EOF
  status=0 out=$dir/out-$1 log=$dir/$1.run/log.txt
  (cd "$dir/repo-$1" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/$1.md") >"$out" 2>&1 || status=$?
}
workers() { grep -c 'worker starts' "$log"; }

for word in partial blocked; do
  run_goal "$word" "RUN-VERIFIES=$word"
  [ "$status" != 0 ] || fail "a run with a blocked task ended with status 0"
  [ "$(workers)" = 1 ] || fail "$word: a second worker repeated the work of the first: $(cat "$log")"
  grep -q "Task 1 (senior) is blocked: its report says $word" "$out" || fail "$word: the orchestrator did not get the report: $(tail -5 "$out")"
done
echo "ok: a report that names no work that is left goes to the orchestrator after the first worker"

run_goal failed "RUN-VERIFIES=failed"
[ "$(workers)" = 2 ] || fail "failed: no second worker for a change that can be wrong: $(cat "$log")"
echo "ok: a report that says failed gets a second worker"

run_goal left "RUN-PARTIAL WRITE=out.txt"
[ "$status" = 0 ] || fail "the run failed: $(tail -5 "$out")"
[ "$(workers)" = 2 ] || fail "no second worker for the work that was left: $(cat "$log")"
grep -q '1 of 1 tasks are merged and reviewed' "$out" || fail "the second worker did not finish the task: $(tail -5 "$out")"
echo "ok: a new worker goes on with the work that a report names as not done"
