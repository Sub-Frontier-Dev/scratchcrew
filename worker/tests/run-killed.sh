#!/usr/bin/env bash
# Tests a check that a signal from outside stops in "scratchcrew run". Such an end says nothing about the
# code: the check runs once more on the same work, without a worker, and a second such end in a row is
# an escalation. The check commands send the signal to their own shell, as the kernel or a person would.
# A check that cannot start, which prints the line of the sandbox and ends with 126, is an escalation at
# once, and no worker gets it.
# Run it from any folder: worker/tests/run-killed.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

plan() { # file, check command
  cat >"$1" <<EOF
# Plan

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=base.txt
Check: \`$2\`
Depends on: none
EOF
}

# The first check is killed and leaves a marker, which git ignores. The second one passes.
mkdir -p "$dir/repo1"
echo killed-once >"$dir/repo1/.gitignore"
new_repo "$dir/repo1"
# shellcheck disable=SC2016  # $$ belongs to the shell of the check
plan "$dir/plan1.md" 'if [ -e killed-once ]; then exit 0; fi; touch killed-once; kill -KILL $$'
(cd "$dir/repo1" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan1.md") >"$dir/out1" 2>&1 || fail "the run failed: $(tail -5 "$dir/out1")"
log=$dir/plan1.run/log.txt
grep -q '1 of 1 tasks are merged and reviewed' "$dir/out1" || fail "the task is not merged: $(tail -5 "$dir/out1")"
grep -q '^[0-9:]* UTC: task 1: the check was stopped by the signal KILL' "$log" || fail "the log does not name the signal: $(cat "$log")"
grep -q '^[0-9:]* UTC: task 1: the check passed$' "$log" || fail "the second check did not pass: $(cat "$log")"
[ "$(grep -c 'worker starts' "$log")" = 1 ] || fail "not one worker: $(cat "$log")"
! grep -q 'fix in the same session' "$log" || fail "the worker got a check that a signal stopped: $(cat "$log")"
echo "ok: a check that a signal stopped runs once more on the same work, without a worker and without a try"

# A check that a signal stops twice in a row goes to the orchestrator, who can run it again.
new_repo "$dir/repo2"
# shellcheck disable=SC2016
plan "$dir/plan2.md" 'kill -TERM $$'
status=0
(cd "$dir/repo2" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan2.md") >"$dir/out2" 2>&1 || status=$?
log=$dir/plan2.run/log.txt
[ "$status" = 3 ] || fail "the run did not end with the status of an escalation: $status $(tail -5 "$dir/out2")"
grep -q 'escalation: task 1 is failed: the machine stopped the check .* 2 times in a row with the signal TERM' "$dir/out2" || fail "no escalation that names the signal: $(tail -5 "$dir/out2")"
[ "$(grep -c 'the check runs' "$log")" = 2 ] || fail "not two checks: $(cat "$log")"
[ "$(grep -c 'worker starts' "$log")" = 1 ] || fail "not one worker: $(cat "$log")"
! grep -q 'fix in the same session' "$log" || fail "the worker got a check that a signal stopped: $(cat "$log")"
(cd "$dir/repo2" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan2.md" --resume --set-check '1=test -f base.txt') >"$dir/out3" 2>&1 || fail "the run with a new check failed: $(tail -5 "$dir/out3")"
grep -q '1 of 1 tasks are merged and reviewed' "$dir/out3" || fail "the new check did not finish the task: $(tail -5 "$dir/out3")"
[ "$(grep -c 'worker starts' "$log")" = 1 ] || fail "a new worker started for the new check: $(cat "$log")"
echo "ok: a check that a signal stops twice in a row is an escalation that names the signal, and a new check finishes the task"

# A check that cannot start says nothing about the code. It goes to the orchestrator at once with the reason
# that it printed. The check command prints that line itself, as `scratchcrew check` does without a sandbox.
new_repo "$dir/repo3"
# shellcheck disable=SC2016
plan "$dir/plan3.md" 'echo "scratchcrew-sandbox: bwrap does not work here, so the check does not run" >&2; exit 126'
status=0
(cd "$dir/repo3" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan3.md") >"$dir/out4" 2>&1 || status=$?
log=$dir/plan3.run/log.txt
[ "$status" = 3 ] || fail "the run did not end with the status of an escalation: $status $(tail -5 "$dir/out4")"
grep -q 'escalation: task 1 is failed: the check .* could not start, so it says nothing about the code. It printed: scratchcrew-sandbox: bwrap does not work here' "$dir/out4" || fail "no escalation that names the reason: $(tail -5 "$dir/out4")"
[ "$(grep -c 'the check runs' "$log")" = 1 ] || fail "the check ran again: $(cat "$log")"
[ "$(grep -c 'worker starts' "$log")" = 1 ] || fail "not one worker: $(cat "$log")"
! grep -q 'fix in the same session' "$log" || fail "the worker got a check that could not start: $(cat "$log")"
echo "ok: a check that cannot start is an escalation at once that names its reason, and no worker gets it"
