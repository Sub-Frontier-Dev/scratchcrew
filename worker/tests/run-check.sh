#!/usr/bin/env bash
# Tests a check that a worker calls wrong in "scratchcrew run", and a new check of the orchestrator.
# Run it from any folder: worker/tests/run-check.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

# A worker that says why its check is wrong goes to the orchestrator at once, and a new check from
# the orchestrator runs on the work that is there, without a new worker.
new_repo "$dir/repo3"
cat >"$dir/plan3.md" <<'EOF'
# Plan

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=base.txt RUN-CHECK-WRONG
Check: `false`
Depends on: none
EOF
status=0
(cd "$dir/repo3" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan3.md") >"$dir/out5" 2>&1 || status=$?
[ "$status" != 0 ] || fail "a run with a blocked task ended with status 0"
# shellcheck disable=SC2016  # the backticks are text of the message
grep -q 'the worker says that the check is wrong: the check is `false`' "$dir/out5" || fail "no escalation with the reason of the worker: $(tail -5 "$dir/out5")"
[ "$(grep -c 'worker starts' "$dir/plan3.run/log.txt")" = 1 ] || fail "more than one worker against a wrong check: $(cat "$dir/plan3.run/log.txt")"
(cd "$dir/repo3" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan3.md" --resume --set-check '1=test -f base.txt') >"$dir/out6" 2>&1 || fail "the run with a new check failed: $(tail -5 "$dir/out6")"
grep -q '1 of 1 tasks are merged and reviewed' "$dir/out6" || fail "the new check did not finish the task: $(tail -5 "$dir/out6")"
[ "$(grep -c 'worker starts' "$dir/plan3.run/log.txt")" = 1 ] || fail "a new worker started for a new check: $(cat "$dir/plan3.run/log.txt")"
echo "ok: a worker can say that its check is wrong, and the orchestrator can set a new check"

# A task that stopped before its merge and that the orchestrator accepts with --done keeps its work.
new_repo "$dir/repo5"
cat >"$dir/plan5.md" <<'EOF5'
# Plan

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=kept.txt RUN-CHECK-WRONG
Check: `false`
Depends on: none
EOF5
(cd "$dir/repo5" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan5.md") >"$dir/out8" 2>&1 || true
(cd "$dir/repo5" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan5.md" --resume --done 1) >"$dir/out9" 2>&1 || fail "the run with --done failed: $(tail -5 "$dir/out9")"
grep -qx kept.txt <<<"$(git -C "$dir/repo5" diff --cached --name-only)" || fail "the work of an accepted task is lost: $(git -C "$dir/repo5" status --short)"
grep -q '^[0-9:]* UTC: task 1: the orchestrator accepts it as it is, and its change gets a review$' "$dir/plan5.run/log.txt" || fail "the accepted work got no review: $(cat "$dir/plan5.run/log.txt")"
grep -q '^[0-9:]* UTC: task 1: review 1: ship$' "$dir/plan5.run/log.txt" || fail "the review of the accepted work did not ship: $(cat "$dir/plan5.run/log.txt")"
grep -q '1 of 1 tasks are merged and reviewed' "$dir/out9" || fail "the run did not end after the review: $(tail -5 "$dir/out9")"
echo "ok: a task that the orchestrator accepts with --done keeps the work that never reached a merge, and gets its review"

# The findings of the review of accepted work go back to the orchestrator, and a second --done
# accepts the work as it is, without another review.
new_repo "$dir/repo7"
cat >"$dir/plan7.md" <<'EOF7'
# Plan

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=kept.txt RUN-CHECK-WRONG RUN-FIX
Check: `false`
Depends on: none
EOF7
(cd "$dir/repo7" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan7.md") >"$dir/out10" 2>&1 || true
status=0
(cd "$dir/repo7" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan7.md" --resume --done 1) >"$dir/out11" 2>&1 || status=$?
[ "$status" != 0 ] || fail "a review with findings of accepted work ended the run: $(tail -5 "$dir/out11")"
grep -q 'the review of the work that the orchestrator accepted found problems' "$dir/out11" || fail "no escalation with the findings: $(tail -8 "$dir/out11")"
(cd "$dir/repo7" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan7.md" --resume --done 1) >"$dir/out12" 2>&1 || fail "the second --done failed: $(tail -5 "$dir/out12")"
[ "$(grep -c '^[0-9:]* UTC: task 1: review [0-9]* starts' "$dir/plan7.run/log.txt")" = 1 ] || fail "the second --done started another review: $(cat "$dir/plan7.run/log.txt")"
grep -qx kept.txt <<<"$(git -C "$dir/repo7" diff --cached --name-only)" || fail "the work of the accepted task is lost: $(git -C "$dir/repo7" status --short)"
echo "ok: the findings of the review of accepted work go to the orchestrator, and a second --done accepts it"

# A check fails when any part of a pipe or of a list fails, not only its last command.
new_repo "$dir/repo6"
git -C "$dir/repo6" worktree add -q "$dir/work6"
for command in 'false | cat' 'false; true' 'no-such-program-here | true'; do
  ! SCRATCHCREW_CONFIG_DIR="$dir/cfg" "$scratchcrew" check --role coder "$dir/repo6" "$dir/work6" "$command" >/dev/null 2>&1 || fail "the check \`$command\` passed"
done
SCRATCHCREW_CONFIG_DIR="$dir/cfg" "$scratchcrew" check --role coder "$dir/repo6" "$dir/work6" 'true | cat && printf x | grep -q x' >/dev/null 2>&1 || fail "a check that passes failed"
# The check of a task and the check of the project run one after the other, until one fails.
! SCRATCHCREW_CONFIG_DIR="$dir/cfg" "$scratchcrew" check --role coder "$dir/repo6" "$dir/work6" 'true' 'false' >/dev/null 2>&1 || fail "a failed second command passed"
! SCRATCHCREW_CONFIG_DIR="$dir/cfg" "$scratchcrew" check --role coder "$dir/repo6" "$dir/work6" 'false' 'touch ran' >/dev/null 2>&1 && [ ! -e "$dir/work6/ran" ] || fail "a command ran after a failed one"
SCRATCHCREW_CONFIG_DIR="$dir/cfg" "$scratchcrew" check --role coder "$dir/repo6" "$dir/work6" 'true' 'touch ran' >/dev/null 2>&1 && [ -e "$dir/work6/ran" ] || fail "the second command of a check that passes did not run"
echo "ok: a check fails when a command of a pipe or a list fails, and its commands run in order"
