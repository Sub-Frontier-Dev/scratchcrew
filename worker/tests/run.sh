#!/usr/bin/env bash
# Tests "scratchcrew run" from end to end, with a fake model server and no real model.
#
# A plan of 4 tasks: a base, two coders that run at the same time, and a join. The first review
# of task 2 asks for a fix. The run is stopped hard while the coders work, and --resume goes on
# with the workers that still run.
# Run it from any folder: worker/tests/run.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

new_repo "$dir/repo"
head=$(git -C "$dir/repo" rev-parse HEAD)
cat >"$dir/plan.md" <<'EOF'
# Plan

## Conventions

Plain text files.

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=base.txt
Check: `test -f base.txt`
Depends on: none

## Task 2: part a

Role: coder, size S.
Goal: RUN-TEST WRITE=a.txt RUN-FIX RUN-AFTER=go killed
Check: `test -f base.txt && test -f a.txt`
Depends on: Task 1

## Task 3: part b

Role: coder, size S.
Goal: RUN-TEST WRITE=b.txt RUN-AFTER=go killed
Check: `test -f base.txt && test -f b.txt`
Depends on: Task 1

## Task 4: join

Role: coder, size S.
Goal: RUN-TEST WRITE=join.txt
Joins: Tasks 2 and 3
Check: `test -f a.txt && test -f b.txt && test -f join.txt`
Depends on: Tasks 2, 3
EOF
run() {
  (cd "$dir/repo" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan.md" "$@")
}

# Stop the run hard while the two coders work, with its whole process group, as a shell tool that
# ends a command does. The workers have their own groups, so their processes go on.
(cd "$dir/repo" && exec setsid env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan.md") >"$dir/out1" 2>"$dir/err1" &
runner=$!
for _ in $(seq 1 240); do
  grep -q '^[0-9:]* UTC: task 3: coder worker starts' "$dir/plan.run/log.txt" 2>/dev/null && break
  sleep 0.5
done
grep -q '^[0-9:]* UTC: task 3: coder worker starts' "$dir/plan.run/log.txt" || fail "the coders did not start: $(cat "$dir/err1")"
grep -q '^[0-9:]* UTC: workers: ' "$dir/plan.run/log.txt" || fail "the log does not say the cap of workers: $(head -3 "$dir/plan.run/log.txt")"
run --resume >/dev/null 2>"$dir/err0" && fail "a second run of the same plan started"
grep -q 'another scratchcrew run of this plan runs' "$dir/err0" || fail "no lock against a second run: $(cat "$dir/err0")"
sleep 1
kill -9 -- "-$runner"
wait "$runner" 2>/dev/null || true
runner=""
echo killed >"$dir/go"
status=0
run --resume >"$dir/out2" 2>"$dir/err2" || status=$?
[ "$status" = 0 ] || fail "the run ended with status $status: $(cat "$dir/out2" "$dir/err2")"
run >/dev/null 2>"$dir/err3" && fail "a second run without --resume started"
grep -q -- '--resume' "$dir/err3" || fail "no hint to --resume: $(cat "$dir/err3")"
run --resume >"$dir/out3" 2>&1 || fail "a resume of a finished run failed: $(cat "$dir/out3")"

grep -q '4 of 4 tasks are merged and reviewed' "$dir/out2" || fail "no summary: $(cat "$dir/out2")"
# The review of the base runs next to the coders, so its milestone can come after the restart.
grep -q '^milestone: task 1, the base, is merged and reviewed' "$dir/out1" "$dir/out2" || fail "no milestone of the base: $(cat "$dir/out1" "$dir/out2")"
grep -q '^milestone: task 4, the join, is merged and reviewed' "$dir/out2" || fail "no milestone of the join: $(cat "$dir/out2")"

# The change is staged and nothing is committed. No work tree, branch or crewbase key is left.
[ "$(git -C "$dir/repo" rev-parse HEAD)" = "$head" ] || fail "scratchcrew run made a commit"
[ "$(git -C "$dir/repo" diff --cached --name-only | LC_ALL=C sort | tr '\n' ' ')" = "a.txt b.txt base.txt join.txt " ] || fail "wrong staged files: $(git -C "$dir/repo" diff --cached --name-only)"
grep -q '^fixed$' "$dir/repo/a.txt" || fail "the fix of task 2 is not merged: $(cat "$dir/repo/a.txt")"
[ "$(git -C "$dir/repo" worktree list | wc -l)" = 1 ] || fail "work trees are left: $(git -C "$dir/repo" worktree list)"
[ -z "$(git -C "$dir/repo" branch --list 'scratchcrew/*')" ] || fail "branches are left: $(git -C "$dir/repo" branch --list 'scratchcrew/*')"
! git -C "$dir/repo" config --get-regexp 'crewbase' >/dev/null || fail "crewbase keys are left"

python3 -I - "$dir/events.jsonl" <<'PY' || exit 1
import json, sys
events = [json.loads(line) for line in open(sys.argv[1])]
def fail(what):
    sys.exit(f"FAIL: {what}")
starts = {e["id"]: e for e in events if e["event"] == "start"}
ends = {e["id"]: e for e in events if e["event"] == "end"}
tasks = [e for e in events if e["event"] == "task"]
def workers(n, kind=None):
    return [e["id"] for e in tasks if e["task_no"] == n and (kind is None or e["kind"] == kind)]
for e in tasks:
    if e["id"] not in starts or e["id"] not in ends:
        fail(f"a worker of the run has no start or end in the event log: {e}")
reviewers = [s for s in starts.values() if s["role"] == "task-reviewer"]
if len(starts) != 5 + 5 or len(reviewers) != 5:
    fail(f"not 5 workers and 5 reviews: {[s['role'] for s in starts.values()]}")
by_worker = {w: n for n in range(1, 5) for w in workers(n)}
for r in reviewers:
    if r.get("parent") not in by_worker:
        fail(f"a review is not a child of a worker of a task: {r}")
verdicts = {n: [e["verdict"] for e in events if e["event"] == "review" and e["task_no"] == n] for n in range(1, 5)}
if verdicts != {1: ["ship"], 2: ["fix first", "ship"], 3: ["ship"], 4: ["ship"]}:
    fail(f"wrong verdicts: {verdicts}")
if len(workers(2, "fix")) != 1:
    fail(f"no fix of task 2 in its session: {workers(2)}")
fix = starts[workers(2, "fix")[0]]
if not fix.get("session"):
    fail(f"the fix did not continue the session: {fix}")
if not str(fix.get("plan", "")).endswith("/plan.md"):
    fail(f"the fix in the session cannot ask the planner, it has no plan: {fix}")
first = {n: starts[workers(n, "work")[0]] for n in range(1, 5)}
base_merge = next(e["time"] for e in events if e["event"] == "merge" and e["task_no"] == 1)
if not (first[2]["time"] > base_merge and first[3]["time"] > base_merge):
    fail("a coder started before the merge of the base")
end2, end3 = ends[first[2]["id"]]["time"], ends[first[3]["id"]]["time"]
if not max(first[2]["time"], first[3]["time"]) < min(end2, end3):
    fail("the two coders did not run at the same time")
merged = {n: min(e["time"] for e in events if e["event"] == "merge" and e["task_no"] == n) for n in range(1, 5)}
if not first[4]["time"] > max(merged[2], merged[3]):
    fail("the join started before both parts were merged")
if not first[4]["time"] > max(e["time"] for e in events if e["event"] == "review" and e["task_no"] in (2, 3)):
    fail("the join started before the reviews of its parts were done")
PY
grep -q 'This task joins the tasks 2, 3 of the plan' "$dir/log.jsonl" || fail "the review of the join does not see its group"
grep -q 'Each of these is a `must fix`, unless the ticket asks for it' "$dir/log.jsonl" || fail "the review of the join does not get the bounds of its fixes"
echo "ok: scratchcrew run starts the parts in parallel after the base, merges, fixes after a review, and resumes"
