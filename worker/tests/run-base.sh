#!/usr/bin/env bash
# Tests that a part starts when the base is merged, before its review, and that a fix of the base
# after its review reaches the part before its check. The checks of the harness judge the change of
# each task alone: the comment that the base writes is a finding for the base, not for the part.
# Run it from any folder: worker/tests/run-base.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

new_repo "$dir/repo6"
cat >"$dir/plan6.md" <<'EOF'
# Plan

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=base.sh RUN-FIX RUN-COMMENT=base.sh
Base: yes
Check: `test -f base.sh`
Depends on: none

## Task 2: part

Role: coder, size S.
Goal: RUN-TEST WRITE=part.txt RUN-AFTER=plan6.run/log.txt task 1: merged and reviewed
Check: `test -f part.txt && grep -q fixed base.sh`
Depends on: Task 1
EOF
(cd "$dir/repo6" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan6.md") >"$dir/out10" 2>&1 || fail "the run failed: $(tail -5 "$dir/out10")"
log=$dir/plan6.run/log.txt
started=$(grep -n '^[0-9:]* UTC: task 2: coder worker starts' "$log" | cut -d: -f1)
reviewed=$(grep -n -m 1 '^[0-9:]* UTC: task 1: review 1: ' "$log" | cut -d: -f1)
[ -n "$started" ] && [ -n "$reviewed" ] && [ "$started" -lt "$reviewed" ] || fail "the part waited for the review of the base: $(cat "$log")"
grep -q '^[0-9:]* UTC: task 2: merged the fixed task 1 into its work tree before its check' "$log" || fail "the fix of the base did not reach the part: $(cat "$log")"
grep -q '2 of 2 tasks are merged and reviewed' "$dir/out10" || fail "the run did not finish: $(tail -5 "$dir/out10")"
finding='base.sh:1: a comment'
grep -q "$finding" <<<"$(grep '# Review of one task' "$dir/log.jsonl" | grep 'WRITE=base.sh')" || fail "the review of the base did not get the comment check of its change"
! grep -q "$finding" <<<"$(grep '# Review of one task' "$dir/log.jsonl" | grep 'WRITE=part.txt')" || fail "the review of the part got a finding on the base"
! grep -q "$finding" "$dir"/plan6.run/task-2-*-work.md || fail "the worker of the part got a finding on the base"
echo "ok: a part starts when the base is merged, a fix of the base after its review reaches the part before its check, and the checks judge each task alone"
