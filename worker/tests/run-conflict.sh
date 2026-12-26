#!/usr/bin/env bash
# Tests a merge conflict in "scratchcrew run", which the worker of the task resolves.
# Run it from any folder: worker/tests/run-conflict.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

# Two parts write the same new file with different lines, so the part that merges second conflicts.
# conflict NAME AFTER_A AFTER_B CHECK_B: runs the plan NAME.md. Part a and part b write their file when
# the log of the run holds their text, and CHECK_B comes before the check of part b.
conflict() {
  local name=$1 repo=$dir/repo-$1
  new_repo "$repo"
  cat >"$dir/$name.md" <<EOF
# Plan

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=base.txt
Depends on: none

## Task 2: part a

Role: coder, size S.
Goal: RUN-TEST WRITE=shared.txt UNIQUE RUN-AFTER=$name.run/log.txt $2
Check: \`test -f shared.txt && ! grep -q '^<<<<<<< ' shared.txt\`
Depends on: Task 1

## Task 3: part b

Role: coder, size S.
Goal: RUN-TEST WRITE=shared.txt UNIQUE RUN-AFTER=$name.run/log.txt $3
Check: \`$4test -f shared.txt && ! grep -q '^<<<<<<< ' shared.txt\`
Depends on: Task 1
EOF
  log=$dir/$name.run/log.txt
  (cd "$repo" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/$name.md") >"$dir/$name.out" 2>&1 || fail "the run $name failed: $(tail -5 "$dir/$name.out")"
  grep -q '3 of 3 tasks are merged and reviewed' "$dir/$name.out" || fail "the conflict was not resolved: $(tail -8 "$dir/$name.out"; tail -8 "$log")"
  [ "$(grep -c 'of task' "$repo/shared.txt")" = 2 ] || fail "the resolved file lacks a part: $(cat "$repo/shared.txt")"
  ! grep -q '^<<<<<<< \|^>>>>>>> ' "$repo/shared.txt" || fail "conflict markers were merged: $(cat "$repo/shared.txt")"
}

# Part a merges while the check of part b runs, so the merge of part b finds the conflict. The check
# of part b waits for part a in the repository of the work, which is the first work tree of git.
# shellcheck disable=SC2016 # the check expands it
in_repository='until git -C "$(git rev-parse --path-format=absolute --git-common-dir)" cat-file -e :shared.txt; do sleep 0.1; done; '
conflict merge 'task 3: the check runs' 'task 3: coder worker starts' "$in_repository"
grep -q 'task 3: a conflict in shared.txt, merged into its work tree for its worker: shared.txt' "$log" || fail "the merge found no conflict: $(cat "$log")"
echo "ok: a merge with a conflict puts the work of the other task into the work tree, and the worker resolves it"

# Part a is merged when the worker of part b ends, so the conflict shows before the check of part b.
conflict check 'task 2: coder worker starts' 'task 2: merged 1 files' ''
grep -q 'task 3: merged the work of other tasks into its work tree before its check, with a conflict in shared.txt' "$log" || fail "no conflict before the check: $(cat "$log")"
echo "ok: a conflict with work that merged before the check goes to the worker, which resolves it"
