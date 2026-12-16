#!/usr/bin/env bash
# Tests "scratchcrew run" with the setting task_reviews = false of [review]: each task is done when its
# check passes, no task-reviewer starts, the part starts after the base without waiting for a
# review, and the summary and the milestones say merged, not reviewed.
# Run it from any folder: worker/tests/run-no-reviews.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

new_repo "$dir/repo"
printf '\n[review]\ntask_reviews = false\n' >>"$dir/cfg/scratchcrew.toml"
cat >"$dir/plan.md" <<'EOF'
# Plan

## Conventions

Plain text files.

## Task 1: base

Role: senior, about 10 minutes.
Goal: RUN-TEST WRITE=base.txt
Check: `test -f base.txt`
Depends on: none

## Task 2: part

Role: coder, about 10 minutes.
Goal: RUN-TEST WRITE=a.txt
Check: `test -f base.txt && test -f a.txt`
Depends on: Task 1
EOF
status=0
(cd "$dir/repo" && env "${settings[@]}" "$scratchcrew" run "$dir/plan.md") >"$dir/out" 2>"$dir/err" || status=$?
[ "$status" = 0 ] || fail "the run ended with status $status: $(cat "$dir/out" "$dir/err")"
grep -q '^scratchcrew run: 2 of 2 tasks are merged, after' "$dir/out" || fail "no summary of merged tasks: $(cat "$dir/out")"
grep -q '^milestone: task 1, the base, is merged\.$' "$dir/out" || fail "no milestone of the base: $(cat "$dir/out")"
[ "$(git -C "$dir/repo" diff --cached --name-only | LC_ALL=C sort | tr '\n' ' ')" = "a.txt base.txt " ] || fail "wrong staged files"
python3 -I - "$dir/events.jsonl" <<'PY' || exit 1
import json, sys
events = [json.loads(line) for line in open(sys.argv[1])]
roles = [e["role"] for e in events if e["event"] == "start"]
if "task-reviewer" in roles:
    sys.exit(f"FAIL: a task-reviewer started: {roles}")
if roles.count("senior") != 1 or roles.count("coder") != 1:
    sys.exit(f"FAIL: not one worker for each task: {roles}")
if any(e["event"] == "review" for e in events):
    sys.exit("FAIL: a review was recorded")
PY
echo "ok: scratchcrew run without task reviews merges each task when its check passes"
