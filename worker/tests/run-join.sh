#!/usr/bin/env bash
# Tests the setting wait_for_review of [review]: by default a join starts when each task that it
# depends on is merged and reviewed, with "none" it starts when they are merged, and with "all" a
# part waits for the review of the base too.
# Run it from any folder: worker/tests/run-join.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

cat >"$dir/plan.md" <<'PLAN'
# Plan

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=base.txt
Base: yes
Check: `test -f base.txt`
Depends on: none

## Task 2: part with a finding in its review

Role: coder, size S.
Goal: RUN-TEST WRITE=two.txt RUN-FIX
Check: `test -f two.txt`
Depends on: Task 1

## Task 3: part

Role: coder, size S.
Goal: RUN-TEST WRITE=three.txt
Check: `test -f three.txt`
Depends on: Task 1

## Task 4: join

Role: senior, size S.
Goal: RUN-TEST WRITE=join.txt
Check: `test -f join.txt && grep -q fixed two.txt`
Depends on: Task 2, Task 3
Joins: Task 2, Task 3
PLAN

# Runs the plan in a new repository with the setting $1, or with the default for an empty $1, and
# gives the log of the run in $log.
run_with() {
  local name=${1:-default}
  new_repo "$dir/repo-$name"
  cp "$dir/plan.md" "$dir/plan-$name.md"
  sed -i '/^\[review\]$/,$d' "$dir/cfg/scratchcrew.toml"
  [ -z "$1" ] || printf '\n[review]\nwait_for_review = "%s"\n' "$1" >>"$dir/cfg/scratchcrew.toml"
  (cd "$dir/repo-$name" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan-$name.md") >"$dir/out-$name" 2>&1 || fail "the run with $name failed: $(tail -5 "$dir/out-$name")"
  grep -q '4 of 4 tasks are merged and reviewed' "$dir/out-$name" || fail "the run with $name did not finish: $(tail -5 "$dir/out-$name")"
  log=$dir/plan-$name.run/log.txt
}
# The number of the first line of the log that matches $1.
line_of() { grep -n -m 1 "^[0-9:]* UTC: $1" "$log" | cut -d: -f1; }
before() { [ -n "$(line_of "$1")" ] && [ -n "$(line_of "$2")" ] && [ "$(line_of "$1")" -lt "$(line_of "$2")" ]; }

run_with ""
before 'task 2: merged and reviewed' 'task 4: senior worker starts' || fail "the join started before the review of task 2 was done: $(cat "$log")"
before 'task 3: merged and reviewed' 'task 4: senior worker starts' || fail "the join started before the review of task 3 was done: $(cat "$log")"
grep -q '^[0-9:]* UTC: task 4: its dependencies are merged, and it starts when the review of tasks [0-9, ]* is done' "$log" || fail "the log does not say what the join waits for: $(cat "$log")"
before 'task 2: coder worker starts' 'task 1: review 1: ' || fail "a part waited for the review of the base without the setting: $(cat "$log")"
! grep -q 'task 4: merged the work of other tasks' "$log" || fail "the join started on work that changed later: $(cat "$log")"

run_with none
before 'task 4: senior worker starts' 'task 2: merged and reviewed' || fail "with none, the join waited for the review of task 2: $(cat "$log")"
! grep -q 'it starts when the review' "$log" || fail "with none, a task waited for a review: $(cat "$log")"

run_with all
before 'task 1: merged and reviewed' 'task 2: coder worker starts' || fail "with all, a part started before the review of the base was done: $(cat "$log")"
before 'task 2: merged and reviewed' 'task 4: senior worker starts' || fail "with all, the join started before the review of task 2 was done: $(cat "$log")"
echo "ok: a join waits for the reviews of its tasks by default, no task waits with none, and each task waits with all"
