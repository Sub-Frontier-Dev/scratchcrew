#!/usr/bin/env bash
# Tests "scratchcrew run" when no model server answers: a worker whose harness ends with status 4
# starts a pause, no worker starts in the pause, the task goes on after it, and the end does not
# count as a try. A stand-in for crewhand ends with status 4 while a file exists.
# Run it from any folder: worker/tests/run-service.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

new_repo "$dir/repo"
real=$(command -v "${CREWHAND_BIN:-crewhand}")
cat >"$dir/harness" <<EOF2
#!/bin/sh
if [ -e "$dir/down" ]; then
  echo start >>"$dir/starts"
  echo "crewhand: cannot reach the model server: no route (after 11 tries)" >&2
  exit 4
fi
exec "$real" "\$@"
EOF2
chmod +x "$dir/harness"
cat >"$dir/plan.md" <<'EOF2'
# Plan

## Conventions

Plain text files.

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=base.txt
Check: `test -f base.txt`
Depends on: none
EOF2
touch "$dir/down"
# The status comes also from a run that ends with an error, and the file is whole once it exists.
(
  status=0
  cd "$dir/repo"
  env "${settings[@]}" CREWHAND_BIN="$dir/harness" "$scratchcrew" run "${quick[@]}" --first-pause 10 "$dir/plan.md" >"$dir/out" 2>"$dir/err" || status=$?
  echo "$status" >"$dir/status.new"
  mv "$dir/status.new" "$dir/status"
) &
log=$dir/plan.run/log.txt
for _ in $(seq 100); do
  grep -q 'ended with status 4' "$log" 2>/dev/null && break
  sleep 0.2
done
grep -q 'task 1: the worker ended with status 4' "$log" || fail "the worker did not end with status 4: $(cat "$log" 2>/dev/null)"
# The run writes its summary after the line of the log.
for _ in $(seq 50); do
  grep -q 'got no answer of the model server' "$dir/plan.run/summary.md" 2>/dev/null && break
  sleep 0.1
done
grep -q 'got no answer of the model server in all its tries, so no new worker of the roles on it starts for 1 minutes' "$dir/plan.run/summary.md" || fail "the summary does not name the pause: $(cat "$dir/plan.run/summary.md")"
sleep 5
[ "$(wc -l <"$dir/starts")" = 1 ] || fail "a worker started in the pause, or the worker tried the dead server again: $(wc -l <"$dir/starts") starts"
[ ! -e "$dir/status" ] || fail "the run ended in the pause with status $(cat "$dir/status"): $(cat "$dir/out")"
rm "$dir/down"
for _ in $(seq 150); do
  [ -e "$dir/status" ] && break
  sleep 1
done
[ "$(cat "$dir/status" 2>/dev/null)" = 0 ] || fail "the run did not end well after the pause: $(cat "$dir/status" 2>/dev/null) $(tail -n 5 "$dir/out" "$dir/err" "$log")"
grep -q '^scratchcrew run: 1 of 1 tasks are merged and reviewed' "$dir/out" || fail "the task is not merged: $(cat "$dir/out")"
[ "$(grep -c 'senior worker starts' "$log")" = 2 ] || fail "not two starts of the worker: $(cat "$log")"
python3 -I - "$dir/plan.run/state.json" <<'PY' || fail "the end without a model server counted as a try, or its count stayed after a worker that ran: $(cat "$dir/plan.run/state.json")"
import json, sys
task = json.load(open(sys.argv[1]))["tasks"]["1"]
assert (task["tries"], task["service_waits"]) == (1, 0), task
PY
echo "ok: without a model server, scratchcrew run pauses, starts no worker, goes on after the pause and counts no try"
