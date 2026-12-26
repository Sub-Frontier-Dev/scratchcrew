#!/usr/bin/env bash
# Tests that a task whose worker reports that it waits for another task waits for that merge,
# gets its code before the check, and merges without the orchestrator.
# Run it from any folder: worker/tests/run-wait.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

new_repo "$dir/repo7"
cat >"$dir/plan7.md" <<'PLAN'
# Plan

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=base.txt
Base: yes
Check: `test -f base.txt`
Depends on: none

## Task 2: slow part

Role: coder, size S.
Goal: RUN-TEST WRITE=two.txt RUN-AFTER=plan7.run/log.txt task 3: waits for the merge of tasks 2
Check: `test -f two.txt`
Depends on: Task 1

## Task 3: part that needs task 2

Role: coder, size S.
Goal: RUN-TEST WRITE=three.txt RUN-WAITS=2
Check: `test -f three.txt && test -f two.txt`
Depends on: Task 1
PLAN
(cd "$dir/repo7" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan7.md") >"$dir/out11" 2>&1 || fail "the run failed: $(tail -5 "$dir/out11")"
log=$dir/plan7.run/log.txt
grep -q '^[0-9:]* UTC: task 3: waits for the merge of tasks 2, then its check runs on their code' "$log" || fail "task 3 did not wait: $(cat "$log")"
grep -q '^[0-9:]* UTC: task 3: merged tasks 2, which it waited for, into its work tree before its check' "$log" || fail "the code of task 2 did not reach task 3: $(cat "$log")"
[ "$(grep -c '^[0-9:]* UTC: task 3: coder worker starts' "$log")" = 1 ] || fail "task 3 got a second worker: $(cat "$log")"
grep -q '3 of 3 tasks are merged and reviewed' "$dir/out11" || fail "the run did not finish: $(tail -5 "$dir/out11")"
echo "ok: a task that waits for another task gets its code at the check and merges without the orchestrator"
