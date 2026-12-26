#!/usr/bin/env bash
# Tests that the check of a task runs on the work that will be merged: the work of the tasks that
# merged while it worked comes into its work tree first. Two parts of one base run at once; the
# check of the slow part needs the file of the fast one, as a build of the whole would.
# Run it from any folder: worker/tests/run-merged.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

new_repo "$dir/repo9"
cat >"$dir/plan9.md" <<'EOF'
# Plan

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=base.sh
Base: yes
Check: `test -f base.sh`
Depends on: none

## Task 2: fast part

Role: coder, size S.
Goal: RUN-TEST WRITE=fast.txt
Check: `test -f fast.txt`
Depends on: Task 1

## Task 3: slow part

Role: coder, size S.
Goal: RUN-TEST WRITE=slow.txt RUN-AFTER=plan9.run/log.txt task 2: merged 1 files
Check: `test -f slow.txt && test -f fast.txt`
Depends on: Task 1
EOF
(cd "$dir/repo9" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan9.md") >"$dir/out19" 2>&1 || fail "the run failed: $(tail -5 "$dir/out19")"
log=$dir/plan9.run/log.txt
merged=$(grep -n -m 1 '^[0-9:]* UTC: task 2: merged 1 files' "$log" | cut -d: -f1)
checked=$(grep -n -m 1 '^[0-9:]* UTC: task 3: the check runs' "$log" | cut -d: -f1)
[ -n "$merged" ] && [ -n "$checked" ] && [ "$merged" -lt "$checked" ] || fail "the fast part did not merge before the check of the slow one: $(cat "$log")"
grep -q "^[0-9:]* UTC: task 3: merged the work of other tasks into its work tree before its check" "$log" || fail "the merged work did not reach the slow part before its check: $(cat "$log")"
! grep -q '^[0-9:]* UTC: task 3: the check failed' "$log" || fail "the check of the slow part ran without the merged work: $(cat "$log")"
grep -q '3 of 3 tasks are merged and reviewed' "$dir/out19" || fail "the run did not finish: $(tail -5 "$dir/out19")"
echo "ok: the check of a task runs on its change together with the work that merged while it worked"
