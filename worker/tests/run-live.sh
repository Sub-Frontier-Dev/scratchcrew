#!/usr/bin/env bash
# Tests decisions on a run that runs: scratchcrew wait returns at an escalation while another task still
# works, and scratchcrew run --resume hands the decision to the running run, which applies it.
# Run it from any folder: worker/tests/run-live.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

new_repo "$dir/repo8"
cat >"$dir/plan8.md" <<'PLAN'
# Plan

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=base.txt
Base: yes
Check: `test -f base.txt`
Depends on: none

## Task 2: part with a wrong check

Role: coder, size S.
Goal: RUN-TEST WRITE=two.txt RUN-CHECK-WRONG
Check: `false`
Depends on: Task 1

## Task 3: slow part

Role: coder, size S.
Goal: RUN-TEST WRITE=three.txt RUN-AFTER=go decided
Check: `test -f three.txt`
Depends on: Task 1

## Task 4: end

Role: coder, size S.
Goal: RUN-TEST WRITE=four.txt
Check: `test -f four.txt`
Depends on: Task 2, Task 3
PLAN
in_repo() { (cd "$dir/repo8" && env "${settings[@]}" "$scratchcrew" "$@"); }
# The folder of the plan, outside the repository, from where an orchestrator hands a decision over.
outside() { (cd "$dir" && env "${settings[@]}" "$scratchcrew" "$@"); }
in_repo run "${quick[@]}" "$dir/plan8.md" >"$dir/out12" 2>&1 &
runner=$!
log=$dir/plan8.run/log.txt

in_repo wait "$dir/plan8.md" --minutes 3 >"$dir/wait1" 2>&1 || fail "scratchcrew wait failed: $(cat "$dir/wait1")"
grep -q 'still runs, and these escalations wait for your decision' "$dir/wait1" || fail "scratchcrew wait did not return at the escalation: $(cat "$dir/wait1")"
grep -q '^- Task 2 (coder) is blocked: .*the check is wrong' "$dir/wait1" || fail "scratchcrew wait did not show task 2: $(cat "$dir/wait1")"
kill -0 "$runner" 2>/dev/null || fail "the run ended before the decision: $(tail -5 "$dir/out12")"

# A decision for a task that still works is refused at once, and nothing is handed over.
if outside run "$dir/plan8.md" --resume --done 3 >"$dir/out13" 2>&1; then fail "a decision for a running task was taken: $(cat "$dir/out13")"; fi
grep -q 'task 3 is running' "$dir/out13" || fail "the refusal names no reason: $(cat "$dir/out13")"

# A note is no decision that cuts into a task, so task 4, which still waits for its start, takes one.
printf 'SCRATCHCREW-NOTE-FOR-A-WAITING-TASK\n' >"$dir/note4.md"
outside run "$dir/plan8.md" --resume --note "4=$dir/note4.md" --set-check '2=test -f two.txt' >"$dir/out14" 2>&1 || fail "the decision was not handed over: $(cat "$dir/out14")"
grep -q 'runs now. It applies these decisions on its next step' "$dir/out14" || fail "no line that the running run applies it: $(cat "$dir/out14")"

# The answer of the running run to the decision wakes the wait, while task 3 still works.
in_repo wait "$dir/plan8.md" --minutes 3 >"$dir/wait2" 2>&1 || fail "the second scratchcrew wait failed: $(cat "$dir/wait2")"
grep -q '^- decision taken: task 2 is ' "$dir/wait2" || fail "scratchcrew wait did not show the answer to the decision: $(cat "$dir/wait2")"
echo decided >"$dir/go"
in_repo wait "$dir/plan8.md" --minutes 3 >"$dir/wait3" 2>&1 || fail "the third scratchcrew wait failed: $(cat "$dir/wait3")"
wait "$runner" || fail "the run did not merge each task: $(tail -5 "$dir/out12")"
runner=""
grep -q '4 of 4 tasks are merged and reviewed' "$dir/wait3" || fail "scratchcrew wait did not show the end: $(cat "$dir/wait3")"
decided=$(grep -n "^[0-9:]* UTC: task 2: the orchestrator sets the check \`test -f two.txt\`" "$log" | cut -d: -f1)
slow_end=$(grep -n '^[0-9:]* UTC: task 3: the worker ended' "$log" | cut -d: -f1)
[ -n "$decided" ] && [ -n "$slow_end" ] && [ "$decided" -lt "$slow_end" ] || fail "the decision did not come while task 3 worked: $(cat "$log")"
grep -q '^[0-9:]* UTC: task 4: the orchestrator adds a note for its next worker' "$log" || fail "the running run did not take the note for the waiting task: $(cat "$log")"
grep -qs 'SCRATCHCREW-NOTE-FOR-A-WAITING-TASK' "$dir"/plan8.run/task-4-*-note.md || fail "the first worker of task 4 did not get the note: $(ls "$dir/plan8.run")"
[ "$(grep -c '^[0-9:]* UTC: start:' "$log")" = 1 ] || fail "a second scratchcrew run started: $(cat "$log")"
[ "$(grep -c '^[0-9:]* UTC: task 2: coder worker starts' "$log")" = 1 ] || fail "task 2 got a second worker: $(cat "$log")"
[ "$(grep -c '^[0-9:]* UTC: task 4: coder worker starts' "$log")" = 1 ] || fail "the note went to a later worker of task 4: $(cat "$log")"
# Without a run that runs, a resume runs the plan itself, and that needs the repository.
if outside run "$dir/plan8.md" --resume >"$dir/out15" 2>&1; then fail "a run outside the repository started: $(cat "$dir/out15")"; fi
grep -q 'run scratchcrew run inside the git repository of the work' "$dir/out15" || fail "the refusal does not name the repository: $(cat "$dir/out15")"
echo "ok: scratchcrew wait shows an escalation while the run goes on, and the answer of the running run to the decision"
