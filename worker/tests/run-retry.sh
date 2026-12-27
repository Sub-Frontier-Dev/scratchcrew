#!/usr/bin/env bash
# Tests that a blocked task that the orchestrator retries starts from the work that other tasks
# merged in the meantime, also when that work conflicts with its own.
# Run it from any folder: worker/tests/run-retry.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

# blocked_run NAME GOAL CHECK: runs a plan of one task that ends blocked, and sets repo, plan, out and log.
blocked_run() {
  repo=$dir/repo-$1 plan=$dir/$1.md out=$dir/out-$1 log=$dir/$1.run/log.txt
  new_repo "$repo"
  cat >"$plan" <<EOF
# Plan

## Task 1: only task

Role: senior, size S.
Goal: RUN-TEST $2
Check: \`$3\`
Depends on: none
EOF
  ! (cd "$repo" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$plan") >"$out" 2>&1 || fail "$1: the task is not blocked: $(tail -5 "$out")"
  grep -q 'Task 1 (senior) is blocked' "$out" || fail "$1: the task is not blocked: $(tail -5 "$out")"
}
# merge_other FILE: stages FILE in the repository, as the merge of another task does.
merge_other() { echo "the work of another task" >"$repo/$1"; git -C "$repo" add "$1"; }
# resume ARGS: goes on with the run after a decision.
resume() { (cd "$repo" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$plan" --resume "$@") >"$out" 2>&1 || fail "the retried task did not finish: $(tail -5 "$out") $(cat "$log")"; }

blocked_run verify "RUN-NEEDS=fixed.txt" "test -f fixed.txt"
merge_other fixed.txt
resume --retry 1
[ "$(grep -c 'worker starts' "$log")" = 2 ] || fail "the retried worker did not see the merged work: $(cat "$log")"
grep -q 'task 1: merged the work of other tasks into its work tree before its new worker$' "$log" || fail "no merge before the new worker: $(cat "$log")"
echo "ok: a retried task that only verifies sees the work that other tasks merged"

blocked_run conflict "WRITE=shared.txt UNIQUE RUN-CHECK-WRONG" "false"
merge_other shared.txt
resume --retry 1 --set-check '1=grep -q "of task 1" shared.txt && grep -q "of another task" shared.txt'
grep -q 'before its new worker, with a conflict in shared.txt' "$log" || fail "no conflict before the new worker: $(cat "$log")"
! grep -q '^<<<<<<<' "$repo/shared.txt" || fail "a conflict marker reached the repository"
echo "ok: the new worker of a retried task resolves a conflict with the merged work"

# A file that one side changed and the other deleted gets no conflict markers, so no worker can resolve it.
blocked_run deleted "WRITE=README.txt RUN-CHECK-WRONG" "false"
git -C "$repo" rm -q README.txt
! (resume --retry 1) 2>/dev/null || fail "a merge that failed started a worker"
grep -q 'Task 1 (senior) is failed: the change does not merge: the merge of the work of other tasks into its work tree failed' "$out" || fail "no escalation for the merge: $(tail -5 "$out")"
resume --retry 1 --set-check '1=test -f README.txt'
[ "$(grep -c 'worker starts' "$log")" = 2 ] || fail "a worker started although the merge failed: $(cat "$log")"
echo "ok: when the merged work does not fit the work tree, the next retry starts in a new one"
