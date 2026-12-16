#!/usr/bin/env bash
# Tests a merge conflict in "scratchcrew run", which the worker of the task resolves.
# Run it from any folder: worker/tests/run-conflict.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

# Two parts write the same new file with different lines. The second merge conflicts, so scratchcrew run
# merges the first part into its work tree, and its worker resolves the markers in its session.
new_repo "$dir/repo2"
cat >"$dir/plan2.md" <<'EOF'
# Plan

## Task 1: base

Role: senior, about 10 minutes.
Goal: RUN-TEST WRITE=base.txt
Depends on: none

## Task 2: part a

Role: coder, about 10 minutes.
Goal: RUN-TEST WRITE=shared.txt UNIQUE
Check: `test -f shared.txt && ! grep -q '^<<<<<<< ' shared.txt`
Depends on: Task 1

## Task 3: part b

Role: coder, about 10 minutes.
Goal: RUN-TEST WRITE=shared.txt UNIQUE
Check: `test -f shared.txt && ! grep -q '^<<<<<<< ' shared.txt`
Depends on: Task 1
EOF
(cd "$dir/repo2" && env "${settings[@]}" "$scratchcrew" run "$dir/plan2.md") >"$dir/out4" 2>&1 || fail "the run with a conflict failed: $(tail -5 "$dir/out4")"
grep -q '3 of 3 tasks are merged and reviewed' "$dir/out4" || fail "the conflict was not resolved: $(tail -8 "$dir/out4"; tail -8 "$dir/plan2.run/log.txt")"
grep -q 'merged into its work tree for its worker: shared.txt' "$dir/plan2.run/log.txt" || fail "no merge into the work tree: $(cat "$dir/plan2.run/log.txt")"
[ "$(grep -c 'of task' "$dir/repo2/shared.txt")" = 2 ] || fail "the resolved file lacks a part: $(cat "$dir/repo2/shared.txt")"
! grep -q '^<<<<<<< \|^>>>>>>> ' "$dir/repo2/shared.txt" || fail "conflict markers were merged: $(cat "$dir/repo2/shared.txt")"
echo "ok: scratchcrew run merges the work of other tasks into a work tree with a conflict, and its worker resolves it"
