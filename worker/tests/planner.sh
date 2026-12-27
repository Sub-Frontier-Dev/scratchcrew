#!/usr/bin/env bash
# Tests the plan check of a planner, scratchcrew plan make and scratchcrew plan fixes, with the fake model.
# Run it from any folder: worker/tests/planner.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$(realpath "$0")")/lib.sh"
start_model
printf -- '- [ ] C1 one\n- [ ] C2 two\n' >"$dir/checklist.md"

printf '# Goal: users BAD-PLAN\n' >"$dir/goal.md"
out=$(run planner "$dir/goal.md" CHECKLIST="$dir/checklist.md" 2>"$dir/err") || fail "the planner failed: $(tail -3 "$dir/err")"
grep -q 'the plan has errors of form' "$dir/err" || fail "the plan check did not send the plan back"
grep -q '^Use: `UserRepository.findActive`.' <<<"$out" || fail "the corrected plan is not the report"
! grep -q '^- error' <<<"$out" || fail "the corrected plan still has errors: $out"
grep -q '^- shape: 3 tasks' <<<"$out" || fail "the plan check gives no shape line: $out"
grep -q '^<!-- scratchcrew-session session-' <<<"$out" || fail "the plan does not name the session of its planner"
! grep -q '^worktree: ' <<<"$out" || fail "the plan names the main checkout as a work tree, and other workers read it: $(head -1 <<<"$out")"
grep -q '^scratchcrew-usage: role=planner requests=2 ' "$dir/err" || fail "no token count of two requests: $(grep scratchcrew-usage "$dir/err")"
! grep -q 'Workers that can run at the same time' "$dir/log.jsonl" || fail "the planner got a number of workers, but a plan is cut by the work"

scratchcrew_in_repo() {
  (cd "$dir/repo" && env FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 \
    SCRATCHCREW_WORKTREES="$dir/worktrees" SCRATCHCREW_EVENTS="$dir/events.jsonl" "$scratchcrew" "$@")
}

# scratchcrew plan revise: the planner of the plan writes only the changed ticket and a row for each must fix.
printf '%s\n' "$out" >"$dir/plan.md"
printf '**1. must fix \342\200\224 the count includes inactive users.**\n' >"$dir/review.md"
out=$(scratchcrew_in_repo plan revise "$dir/plan.md" "$dir/review.md" --checklist "$dir/checklist.md" 2>"$dir/revise.err") \
  || fail "scratchcrew plan revise failed: $(tail -5 "$dir/revise.err")"
grep -q 'the number of active users' <<<"$out" || fail "the changed ticket is not in the revised plan: $out"
grep -q '^## Task 1: list users' <<<"$out" || fail "the revision lost a ticket that it did not change: $out"
grep -q '^| 1 | Task 3, step 1 |' <<<"$out" || fail "the revised plan has no row for the must fix: $out"
! grep -q '^- error' <<<"$out" || fail "the revised plan has errors: $out"
[ "$(grep -c '^<!-- scratchcrew-session session-' <<<"$out")" = 1 ] || fail "the revised plan names its session once: $out"

# scratchcrew plan make: a plan of one part with three tasks goes on with the skeleton, the skeleton goes
# back with its numbers, then the tickets follow in the same session.
# A fact of a task of the coder needs the container service, which the settings give the coder.
printf '# Goal: users SKELETON-GOAL\n' >"$dir/skeleton-goal.md"
printf '[sandbox]\ncontainers = ["coder"]\n' >>"$dir/cfg/scratchcrew.toml"
# An older pasta cannot give a role with containers a network of its own.
! old_pasta "$scratchcrew" || printf 'host_network = ["coder"]\n' >>"$dir/cfg/scratchcrew.toml"
python3 -c 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "$dir/docker.sock"
out=$(DOCKER_HOST="unix://$dir/docker.sock" scratchcrew_in_repo plan make "$dir/skeleton-goal.md" --checklist "$dir/checklist.md" 2>"$dir/make.err") \
  || fail "scratchcrew plan make failed: $(tail -5 "$dir/make.err")"
why=$(grep -o 'The fact `the container service answers` does not hold.\{0,600\}' "$dir/log.jsonl" | head -1) || true
[ -z "$why" ] || fail "a fact of a task of the coder ran without the container service of the coder: $why. The end of the log of plan make: $(tail -5 "$dir/make.err")"
grep -q 'the plan of one task does not fit: it has 3 tasks' "$dir/make.err" || fail "the plan of one part did not go on with the skeleton: $(tail -5 "$dir/make.err")"
grep -q '^- form: several parts: the checklist has 2 lines, which one coder task holds, but the plan of one task did not fit: it has 3 tasks' <<<"$out" \
  || fail "the plan does not name its form: $out"
grep -q 'the skeleton misses its targets, round 1 of 2' "$dir/make.err" || fail "the skeleton did not go back: $(tail -5 "$dir/make.err")"
grep -q 'not met: coder tasks with more than 3 files: 2' "$dir/make.err" || fail "the numbers of the skeleton are missing: $(cat "$dir/make.err")"
grep -q 'not met: new files of product code that no item of `New:` names: `a.kt`, `b.kt`, `c.kt`, `d.kt`' "$dir/make.err" || fail "the new files that the design does not name are missing: $(cat "$dir/make.err")"
! grep -q 'round 2 of 2' "$dir/make.err" || fail "a corrected skeleton went back again"
! grep -q '^worktree: ' <<<"$out" || fail "scratchcrew plan make names the main checkout as a work tree: $(head -1 <<<"$out")"
grep -q '^## Task 3: count users' <<<"$out" || fail "the tickets are not the report: $out"
grep -q '^## Plan check' <<<"$out" && ! grep -q '^- error' <<<"$out" || fail "the plan of scratchcrew plan make has errors: $out"
grep -q '^<!-- scratchcrew-session session-' <<<"$out" || fail "the plan of scratchcrew plan make names no session: $out"
grep -q 'ran with the exit status 0, but its output does not hold `tool 4`. The end of its output: tool 3. The whole output is in' "$dir/log.jsonl" \
  || fail "a wrong fact did not go back to the planner"
[ "$(cat "$dir"/fact-*.out)" = "tool 3" ] || fail "the whole output of the wrong fact is not beside the goal: $(ls "$dir")"
grep -q '^| the folder is a copy ' <<<"$out" && ! grep -q 'the tool is new' <<<"$out" || fail "the plan does not hold the corrected facts: $out"
! grep -q 'Nobody proved the fact' <<<"$out" || fail "the proof of a fact did not run: $out"
[ -z "$(find "$dir" -name 'fact-made' -not -path '*/.git/*')" ] || fail "the command of a fact changed the repository, or its copy stayed"
[ "$(grep -c 'SKELETON-GOAL' "$dir/log.jsonl")" -ge 3 ] || fail "the steps did not run in one session"

# A goal of one part: one step writes the plan of one task, with the notes of the research in its first message.
printf '# Goal: users ONE-PART-GOAL\n' >"$dir/one-part-goal.md"
printf 'The cause is in RESEARCH-NOTE src/UserRepository.kt.\n' >"$dir/research.md"
out=$(scratchcrew_in_repo plan make "$dir/one-part-goal.md" --checklist "$dir/checklist.md" --notes "$dir/research.md" 2>"$dir/one.err") \
  || fail "scratchcrew plan make of one part failed: $(tail -5 "$dir/one.err")"
grep -q '^- form: one part: the checklist has 2 lines' <<<"$out" || fail "the plan of one part names no form: $out"
! grep -q '^- error' <<<"$out" || fail "the plan of one part has errors: $out"
[ "$(grep -c '^## Task ' <<<"$out")" = 1 ] || fail "the plan of one part has more than one task: $out"
grep -q 'RESEARCH-NOTE' "$dir/log.jsonl" || fail "the notes of the research did not reach the planner"

# scratchcrew plan fixes: a report that is too large for one worker goes to a planner, whose plan gets the
# plan check and the rounds of corrections. A plan that stays wrong ends with exit status 3.
fixes_of() { # name, first line of the report, number of findings, options
  { printf 'Status: done\n\n%s\n\n' "$2"; for n in $(seq "$3"); do printf '%s. `must fix`, `src/UserRepository.kt:%s`: wrong.\n' "$n" "$n"; done; } >"$dir/$1.md"
  status=0
  out=$(scratchcrew_in_repo plan fixes "$dir/$1.md" "${@:4}" 2>"$dir/$1.err") || status=$?
}
fixes_of fixes-report FIXES-REPORT 7 --check 'make test'
[ "$status" = 0 ] || fail "scratchcrew plan fixes gave the exit status $status for a plan that its planner corrected: $(tail -5 "$dir/fixes-report.err")"
grep -q 'the report has 7 findings' "$dir/fixes-report.err" || fail "scratchcrew plan fixes does not say why the planner writes the fix tasks: $(cat "$dir/fixes-report.err")"
printf '%s\n' "$out" >"$dir/fixes.md"
"$scratchcrew" plan check "$dir/fixes.md" >"$dir/fixes.check" || fail "the fix tasks of the planner have errors: $(cat "$dir/fixes.check")"
[ "$(grep -c '^## Task ' <<<"$out")" = 2 ] || fail "the plan does not hold the two fix tasks of the planner: $out"
[ -f "$dir/fixes-report.corrections-1.md" ] && [ ! -e "$dir/fixes-report.corrections-2.md" ] || fail "the planner did not get one round of corrections: $(ls "$dir")"
grep -q '^- error: Task 1: the command of the line' "$dir/fixes-report.corrections-1.md" || fail "the check with prose did not go back: $(cat "$dir/fixes-report.corrections-1.md")"
grep -q '^- error: Task 2 reads `src/UserOrder.kt`, which only task 1 writes' "$dir/fixes-report.corrections-1.md" || fail "the missing dependency did not go back: $(cat "$dir/fixes-report.corrections-1.md")"
grep -q "^<!-- scratchcrew-session session-.* $dir/fixes-report.md -->" <<<"$out" || fail "the fix tasks do not name the session of their planner: $out"
grep -q '^- error: Task 2 is the last task, but its `Check` does not end with' "$dir/fixes-report.corrections-1.md" || fail "the missing proof of the work did not go back: $(cat "$dir/fixes-report.corrections-1.md")"
fixes_of wrong-report 'FIXES-REPORT FIXES-STAY-WRONG' 7 --check 'make test'
[ "$status" = 3 ] || fail "fix tasks with errors gave the exit status $status"
grep -q '^- error: Task 1: the command of the line' <<<"$out" || fail "the plan does not name the errors that are left: $out"
fixes_of blocked-report 'FIXES-REPORT FIXES-BLOCKED' 7 --check 'make test'
[ "$status" = 3 ] && grep -q '^Which order is right?' <<<"$out" || fail "the question of a planner that is blocked in a correction does not come out, with the exit status $status: $out"
# With the plan of the work, the planner gets that plan and the check of its last task. The settings of the
# caller for another worker reach neither the first step nor the correction: delegate refuses the task number.
printf '# Plan\n\nFOREIGN-PLAN\n' >"$dir/foreign.md"
TASK_NO=3 PLAN="$dir/foreign.md" CHECKLIST="$dir/checklist.md" fixes_of plan-report FIXES-REPORT 7 --plan "$dir/fixes.md"
[ "$status" = 0 ] || fail "scratchcrew plan fixes with a plan gave the exit status $status: $(tail -5 "$dir/plan-report.err")"
grep -q '^This command proves the whole work: `( grep -q count src/UserCount.kt ) && ( make test )`$' "$dir/plan-report.fix-tasks.md" || fail "the planner did not get the check of the work: $(cat "$dir/plan-report.fix-tasks.md")"
grep -q 'The plan of the whole work.*Task 2: count in the order.*The plan of the fix tasks' "$dir/log.jsonl" || fail "the planner did not get the plan of the work"
[ -f "$dir/plan-report.corrections-1.md" ] || fail "the planner with the plan of the work got no correction: $(ls "$dir")"
! grep -q 'FOREIGN-PLAN' "$dir/log.jsonl" || fail "the plan of the caller reached the planner"
! grep -q 'the plan has errors of form' "$dir/plan-report.err" || fail "the checklist of the caller reached the planner: $(cat "$dir/plan-report.err")"
fixes_of small-report FIXES-REPORT 1 --check 'make test'
[ "$status" = 0 ] && [ "$(grep -c '^## Task ' <<<"$out")" = 1 ] && [ ! -e "$dir/small-report.fix-tasks.md" ] || fail "a small report did not give the plan of one task without a planner: $out"
echo "ok: a planner gets its plan check, scratchcrew plan revise splices the changed tickets, scratchcrew plan make goes from a plan of one task that does not fit to the skeleton and the tickets in one session, writes a plan of one part in one step, and scratchcrew plan fixes checks the fix tasks of the planner"
