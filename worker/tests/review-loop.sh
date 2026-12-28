#!/usr/bin/env bash
# Tests the review loop of scratchcrew delegate and the join review, with the fake model.
# Run it from any folder: worker/tests/review-loop.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$(realpath "$0")")/lib.sh"
start_model

# The review of the harness: a finding goes back to the coder, and the second review ships. The
# coder starts from staged work of others, which is neither its change nor a finding of its review.
for i in $(seq 1 20); do echo "// other $i"; echo "val o$i = $i"; done >"$dir/repo/src/Other.kt"
git -C "$dir/repo" add src/Other.kt
printf '## Task\n\nREVIEW-LOOP: add a count (checklist C12).\n' >"$dir/review.md"
out=$(run coder "$dir/review.md" REVIEW=1 2>"$dir/err") || fail "the coder with a review failed: $(tail -3 "$dir/err")"
grep -q 'review 2 of 2' "$dir/err" || fail "no second review: $(grep -i review "$dir/err")"
grep -q '^Fixed REVIEW-FINDING-1' <<<"$out" || fail "the fixed report is not the report: $out"
grep -q '^Review 2 of the task-reviewer: ship' <<<"$out" || fail "no ship after the fix: $out"
grep -q '^scratchcrew-usage-review: role=task-reviewer ' "$dir/err" || fail "no token count of the review: $(cat "$dir/err")"
grep -q '^scratchcrew-usage: role=coder requests=4 ' <<<"$(tail -n 1 "$dir/err")" || fail "the last token line is not that of the coder: $(tail -n 2 "$dir/err")"
grep -q "src/UserCount.kt: 50% of the lines are comments" "$dir/log.jsonl" || fail "the review copy does not hold the change of the coder: $(grep -o "Tool said: .*" <<<"$out" | head -1)"
grep -q "src/UserCount.kt:41: a comment that" "$dir/log.jsonl" || fail "the review got no finding for a comment with the checklist line of the task"
# The change of the coder is kept under refs/scratchcrew/work, also after its work tree is gone.
kept=$(git -C "$dir/repo" for-each-ref --count=1 --sort=-committerdate --format='%(refname)' refs/scratchcrew/work)
[ -n "$kept" ] || fail "no change was kept under refs/scratchcrew/work"
git -C "$dir/repo" cat-file -e "$kept:src/UserCount.kt" || fail "the kept change has no src/UserCount.kt: $kept"
[ "$(git -C "$dir/repo" diff --name-only "$kept~1" "$kept")" = src/UserCount.kt ] || fail "the kept change holds more than the change of the coder"
! grep -q 'src/Other.kt: ' "$dir/log.jsonl" || fail "the review judged the staged work of others"
git -C "$dir/repo" rm -q --cached src/Other.kt && rm "$dir/repo/src/Other.kt"
work=$(sed -n '/^worktree: /{s///p;q}' <<<"$out")
git -C "$dir/repo" worktree remove --force "$work"
git -C "$dir/repo" cat-file -e "$kept:src/UserCount.kt" || fail "the kept change is gone with its work tree"

# The event log: the coder and its two reviewers, with the reviewers as its children.
python3 - "$dir/events.jsonl" <<'PY' || fail "wrong event log: $(tail -n 5 "$dir/events.jsonl")"
import json, sys
events = [json.loads(line) for line in open(sys.argv[1])]
coder = [e for e in events if e["event"] == "start" and e["role"] == "coder"][-1]
reviewers = [e for e in events if e["event"] == "start" and e.get("parent") == coder["id"]]
assert [e["role"] for e in reviewers] == ["task-reviewer", "task-reviewer"], reviewers
assert coder["model"] == "coder", coder
verdicts = [e["verdict"] for e in events if e["event"] == "review" and e["id"] == coder["id"]]
assert verdicts == ["fix first", "ship"], verdicts
end = [e for e in events if e["event"] == "end" and e["id"] == coder["id"]][0]
assert end["requests"] == 4 and end["status"] == 0 and end["report"] == "done", end
assert any(e["event"] == "session" and e["id"] == coder["id"] for e in events)
PY

# The automatic checks go to the worker itself before it ends, once. It fixes the finding, so its
# report holds none, and no review has to make it.
printf '## Task\n\nCHECKS-FIX: add a sum (checklist C12).\n' >"$dir/checks-fix.md"
out=$(run coder "$dir/checks-fix.md" 2>"$dir/err") || fail "the coder with a finding of the checks failed: $(tail -3 "$dir/err")"
grep -q '^Removed the comment' <<<"$out" || fail "the report after the automatic checks is not the report: $out"
! grep -q 'a comment that' <<<"$out" || fail "the fixed finding is still in the report: $out"
work=$(sed -n '/^worktree: /{s///p;q}' <<<"$out")
[ "$(cat "$work/src/Sum.kt")" = "val sum = 3" ] || fail "the worker did not fix the finding: $(cat "$work/src/Sum.kt")"
git -C "$dir/repo" worktree remove --force "$work"

# A finding that stays after the second review goes to the caller.
printf '## Task\n\nREVIEW-LOOP REVIEW-STUCK: add a count.\n' >"$dir/stuck.md"
out=$(run coder "$dir/stuck.md" REVIEW=1 2>"$dir/err") || fail "the coder with a stuck review failed: $(tail -3 "$dir/err")"
grep -q '^After 2 reviews, these findings remain' <<<"$out" || fail "the findings that remain are not in the report: $out"
grep -q 'REVIEW-FINDING-1' <<<"$out" || fail "the finding is not in the report: $out"
# A review that finds nothing and gives no verdict line is a ship, and the worker ends well.
printf '## Task\n\nREVIEW-LOOP NO-VERDICT: add a count.\n' >"$dir/no-verdict.md"
out=$(run coder "$dir/no-verdict.md" REVIEW=1 2>"$dir/err") || fail "a review without a verdict line ended the worker with an error: $(tail -3 "$dir/err")"
grep -q '^Review 1 of the task-reviewer: ship' <<<"$out" || fail "a review without findings is no ship: $out"
grep -q '^scratchcrew-usage: role=coder ' "$dir/err" || fail "no token count after a review without a verdict line"
# The Check of the task runs once before the review, and the reviewer reads how it ended. Without
# a working bwrap no check command runs, and the reviewer hears that it says nothing.
bwrap --ro-bind / / true 2>/dev/null && ran=("It passed." "It failed with exit status 3.") || ran=("says nothing about the code" "says nothing about the code")
for n in 0 1; do
  command=$([ "$n" = 0 ] && echo 'grep -c count src/UserCount.kt' || echo 'echo CHECK-OUT; exit 3')
  printf '## Task\n\nREVIEW-LOOP NO-VERDICT: add a count.\nCheck: `%s`\n' "$command" >"$dir/check.md"
  run coder "$dir/check.md" REVIEW=1 >/dev/null 2>"$dir/err" || fail "the coder with a check failed: $(tail -3 "$dir/err")"
  review=$(grep -F '# Review of one task' "$dir/log.jsonl" | tail -n 1)
  grep -qF "## The check of the harness" <<<"$review" && grep -qF "${ran[$n]}" <<<"$review" || fail "the reviewer does not read the check \`$command\`: $review"
done
# While the review runs, the coder waits for its reviewer, and the reviewer works.
printf '## Task\n\nREVIEW-LOOP NO-VERDICT REVIEW-WAIT: add a count.\n' >"$dir/wait.md"
run coder "$dir/wait.md" REVIEW=1 >"$dir/wait.out" 2>"$dir/wait.err" &
waited=$!
workers_show "$dir/workers.txt" '  coder  .*  waiting [0-9]* min for task-reviewer w-' || fail "the coder does not wait for its review: $(cat "$dir/workers.txt")"
reviewer=$(grep -o 'waiting [0-9]* min for task-reviewer [^,]*' "$dir/workers.txt" | cut -d' ' -f6)
grep -q "^$reviewer  task-reviewer  .*  running " "$dir/workers.txt" || fail "the reviewer $reviewer does not run: $(cat "$dir/workers.txt")"
wait "$waited" || fail "the coder that waited for its review failed: $(tail -3 "$dir/wait.err")"
# A join task gets a review of the change of its whole group, from the start of the group.
printf '## Task 1: count\n\nREVIEW-LOOP: add a count.\n\n## Task 2: join\n\nREVIEW-LOOP: join the count.\nJoins: Task 1\nDepends on: Task 1\n' >"$dir/plan.md"
out=$(run coder "$dir/plan.md" TASK_NO=1 REVIEW=1 2>"$dir/err") || fail "task 1 of the plan failed: $(tail -3 "$dir/err")"
first=$(awk '$1 == 1 {print $2; exit}' "$dir/plan.starts")
[ -n "$first" ] || fail "no start commit of task 1 in plan.starts"
work=$(sed -n '/^worktree: /{s///p;q}' <<<"$out")
cp "$work/src/UserCount.kt" "$dir/repo/src/"
git -C "$dir/repo" add src/UserCount.kt
git -C "$dir/repo" -c user.name=test -c user.email=test@localhost commit -qm "task 1"
out=$(run coder "$dir/plan.md" TASK_NO=2 REVIEW=1 2>"$dir/err") || fail "the join task failed: $(tail -3 "$dir/err")"
grep -q "This task joins the tasks 1 of the plan.*git diff $first HEAD" "$dir/log.jsonl" || fail "the review of the join does not see its group"
grep -q 'Each of these is a `must fix`, unless the ticket asks for it' "$dir/log.jsonl" || fail "the review of the join does not get the bounds of its fixes"
grep -q '^Review 2 of the task-reviewer: ship' <<<"$out" || fail "the join review did not ship: $out"

# The reviewer of an iteration hears where its change is, and hears of a run of the product only with
# the setting. The fake model ships each task that starts with "# Review of one task".
printf '# Review of one task\n\nITERATION-REVIEW\n' >"$dir/iteration.md"
seen() { grep 'ITERATION-REVIEW' "$dir/log.jsonl" | tail -n 1; }
run reviewer "$dir/iteration.md" >/dev/null 2>"$dir/err" || fail "the review of committed work failed: $(tail -3 "$dir/err")"
grep -q 'Your task names the range of the change' <<<"$(seen)" || fail "a reviewer of committed work does not hear of the range"
echo 'val staged = 1' >"$dir/repo/src/Staged.kt"
git -C "$dir/repo" add src/Staged.kt
run reviewer "$dir/iteration.md" >/dev/null 2>"$dir/err" || fail "the review of staged work failed: $(tail -3 "$dir/err")"
grep -q 'The last commit of your copy holds the change' <<<"$(seen)" || fail "a reviewer of staged work does not hear where the change is"
! grep -q '## Run the product' <<<"$(seen)" || fail "a reviewer runs the product without the setting"
printf '\n[review]\niteration_runs_product = true\n' >>"$dir/cfg/scratchcrew.toml"
run reviewer "$dir/iteration.md" >/dev/null 2>"$dir/err" || fail "the review with a run of the product failed: $(tail -3 "$dir/err")"
grep -q '## Run the product' <<<"$(seen)" || fail "a reviewer does not hear that it runs the product"
run plan-reviewer "$dir/iteration.md" >/dev/null 2>"$dir/err" || fail "the review of a plan failed: $(tail -3 "$dir/err")"
! grep -q '## The change under review' <<<"$(seen)" || fail "a reviewer of a plan gets the instructions of another review"
echo "ok: the review loop, the kept change, the event log, the wait for a review, the join review and the kinds of review work"
