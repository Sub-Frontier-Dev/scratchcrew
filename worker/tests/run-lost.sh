#!/usr/bin/env bash
# Tests the recovery of a lost worker by "scratchcrew run", with a fake model server and no real model.
#
# The run and the worker of its one task stop hard in the middle of the work, as when the computer
# stops. --resume goes on in the session of that worker, with a note that the harness stopped. In a
# second run the session of the lost worker is gone, so a new worker starts.
# Run it from any folder: worker/tests/run-lost.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"
settings+=(SCRATCHCREW_WORKER_HOME="$dir/home")

# A plan of one task whose first request starts a long wait, in the repository $dir/$1.
plan_for() { # name
  new_repo "$dir/$1"
  cat >"$dir/$1.md" <<EOF
# Plan

## Task 1: lost

Role: coder, size S.
Goal: RUN-TEST RUN-LOST WRITE=$1.txt
Check: \`test -f $1.txt\`
Depends on: none
EOF
}

# Starts the run of plan $1, waits until its worker waits in its first command, and stops the run and
# the worker hard, each with its process group.
lose_worker() { # name
  (cd "$dir/$1" && exec setsid env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/$1.md") >"$dir/$1.out1" 2>&1 &
  runner=$!
  for _ in $(seq 1 120); do
    grep -q "WRITE=$1.txt" "$dir/log.jsonl" 2>/dev/null && break
    sleep 0.5
  done
  grep -q "WRITE=$1.txt" "$dir/log.jsonl" || fail "the worker of $1 asked no model: $(cat "$dir/$1.out1")"
  # The harness records the answer before it starts the command, which makes the marker file.
  local marker=""
  for _ in $(seq 1 120); do
    marker=$(find "$dir" -name lost-started -not -path '*/.git/*' -print -quit 2>/dev/null)
    [ -z "$marker" ] || break
    sleep 0.1
  done
  [ -n "$marker" ] || fail "the first command of the worker of $1 did not start: $(cat "$dir/$1.out1")"
  rm "$marker"
  worker=$(jq -r '.tasks."1".job.pid' "$dir/$1.run/state.json")
  kill -9 -- "-$runner" "-$worker"
  wait "$runner" 2>/dev/null || true
  runner=""
}

resume() { # name
  (cd "$dir/$1" && env "${settings[@]}" "$scratchcrew" run "${quick[@]}" "$dir/$1.md" --resume) >"$dir/$1.out2" 2>&1 || fail "the resume of $1 failed: $(tail -5 "$dir/$1.out2")"
  grep -q '1 of 1 tasks are merged and reviewed' "$dir/$1.out2" || fail "the task of $1 did not end: $(cat "$dir/$1.out2")"
  grep -qx "$1.txt" <<<"$(git -C "$dir/$1" diff --cached --name-only)" || fail "the change of $1 is not staged: $(git -C "$dir/$1" status --short)"
}

plan_for resumed
lose_worker resumed
resume resumed
grep -q 'task 1: the worker .* was lost, so its session session-.* goes on in ' "$dir/resumed.run/log.txt" || fail "the lost worker did not go on in its session: $(cat "$dir/resumed.run/log.txt")"
# The request after the note holds the task, the call that the stop cut off and its closing result.
jq -s -e '[.[] | select(.user | contains("The harness stopped while you worked") and contains("WRITE=resumed.txt"))] | length > 0 and all(.messages > 4)' "$dir/log.jsonl" >/dev/null ||
  fail "the session did not go on with its history and the note"
grep -q 'task 1: coder fix in the same session starts' "$dir/resumed.run/log.txt" || fail "no worker went on in the session: $(cat "$dir/resumed.run/log.txt")"

plan_for fresh
lose_worker fresh
rm -rf "$dir/home/sessions"
resume fresh
grep -q 'task 1: the worker .* was lost, and its session was not found, so the step starts again' "$dir/fresh.run/log.txt" ||
  fail "a lost worker without a session did not start again: $(cat "$dir/fresh.run/log.txt")"
jq -s -e '[.[] | select(.user | contains("The harness stopped while you worked") and contains("WRITE=fresh.txt"))] | length == 0' "$dir/log.jsonl" >/dev/null ||
  fail "a new worker got the note of a lost session"
echo "ok: a lost worker goes on in its session after a resume, and a new worker starts when its session is gone"
