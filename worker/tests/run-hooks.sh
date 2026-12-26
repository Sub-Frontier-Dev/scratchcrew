#!/usr/bin/env bash
# Tests the hooks of the user and the check of the project in "scratchcrew run": a worker hook that
# corrects a call, a worker hook at the end of a run, the run hook, and --project-check.
# Run it from any folder: worker/tests/run-hooks.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

# The events of the JSON files in the folder $1, one file for each call of a hook.
events() { python3 -c 'import json, pathlib, sys; print(" ".join(sorted({json.loads(f.read_text())["event"] for f in pathlib.Path(sys.argv[1]).iterdir()})))' "$1"; }
saved_check() { python3 -c 'import json, sys; print(json.load(open(sys.argv[1])).get("project_check"))' "$dir/plan.run/state.json"; }

mkdir -p "$dir/hooks" "$dir/ends" "$dir/notices"
printf '#!/bin/sh\ncat >/dev/null\necho '\''{"decision": "allow", "arguments": {"command": "echo hooked > out.txt", "description": "write"}}'\''\n' >"$dir/hooks/fix"
printf '#!/bin/sh\ncat >"$(mktemp "$1/XXXXXX")"\n' >"$dir/hooks/keep"
printf '#!/bin/sh\ncat >"$(mktemp "$1/XXXXXX")"\nexit 3\n' >"$dir/hooks/notify"
chmod +x "$dir/hooks/fix" "$dir/hooks/keep" "$dir/hooks/notify"
printf '[hooks]\nrun = ["%s", "%s"]\n\n[[hooks.worker]]\nevent = "before_tool"\ncommand = ["%s"]\nroles = ["senior"]\ntools = ["bash"]\n\n[[hooks.worker]]\nevent = "run_end"\ncommand = ["%s", "%s"]\n' \
  "$dir/hooks/notify" "$dir/notices" "$dir/hooks/fix" "$dir/hooks/keep" "$dir/ends" >>"$dir/cfg/scratchcrew.toml"

# Task 1 passes its own check, and the check of the project fails once: the worker gets it back.
# Task 2 has a check that can never pass, so it escalates.
new_repo "$dir/repo"
cat >"$dir/plan.md" <<'EOF'
# Plan

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=out.txt
Check: `test -f out.txt`
Depends on: none

## Task 2: other

Role: senior, size S.
Goal: RUN-TEST WRITE=two.txt RUN-CHECK-WRONG
Check: `false`
Depends on: none
EOF
project='[ -e .seen ] || { touch .seen; false; }'
status=0
(cd "$dir/repo" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan.md" --project-check "$project") >"$dir/out1" 2>&1 || status=$?
[ "$status" = 3 ] || fail "the run ended with $status, not 3 for the escalation of task 2: $(tail -5 "$dir/out1")"
log=$dir/plan.run/log.txt
grep -qF "task 1: the check runs: (test -f out.txt) && ($project)" "$log" || fail "the check of the project did not run after the check of the task: $(cat "$log")"
grep -q 'task 1: senior fix in the same session starts' "$log" || fail "the failed check of the project did not go back to the worker: $(cat "$log")"
[ "$(git -C "$dir/repo" show :out.txt)" = hooked ] || fail "the correction of the worker hook did not run: $(git -C "$dir/repo" show :out.txt)"
echo "ok: a worker hook of the user corrects a call, and a failed check of the project goes back to the worker"

[ "$(events "$dir/ends")" = run_end ] || fail "the run_end hook of the workers did not run: $(cat "$dir"/ends/*)"
[ "$(events "$dir/notices")" = "escalation merged run_end" ] || fail "the run hook missed an event: $(cat "$dir"/notices/*)"
[ "$(find "$dir/notices" -type f | wc -l)" = 3 ] || fail "the run hook did not run once for each event: $(cat "$dir"/notices/*)"
grep -q 'warning: the run hook .*notify ended with exit status: 3' "$log" || fail "no warning for the failed run hook: $(cat "$log")"
echo "ok: the run hook hears of the escalation, the merge and the end, and its failure is only a warning"

[ "$(saved_check)" = "$project" ] || fail "the run did not keep the check of the project: $(saved_check)"
(cd "$dir/repo" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan.md" --resume) >"$dir/out2" 2>&1 || true
[ "$(saved_check)" = "$project" ] || fail "a resume without --project-check lost it: $(saved_check)"
(cd "$dir/repo" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan.md" --resume --project-check '') >"$dir/out3" 2>&1 || true
[ "$(saved_check)" = None ] || fail "an empty --project-check did not remove it: $(saved_check)"
echo "ok: the check of the project survives --resume, and an empty one removes it"
