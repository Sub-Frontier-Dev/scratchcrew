#!/usr/bin/env bash
# Tests "scratchcrew run" with too little free memory: one job at a time.
# Run it from any folder: worker/tests/run-memory.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

# With too little free memory, no job starts while another runs, and the run still finishes.
mkdir -p "$dir/cfg4"
cp "$dir/cfg/token" "$dir/cfg4/token"
{ cat "$dir/cfg/scratchcrew.toml"; printf '\n[run]\nmin_free_mb = 100000000\n'; } >"$dir/cfg4/scratchcrew.toml"
new_repo "$dir/repo4"
cat >"$dir/plan4.md" <<'EOF2'
# Plan

## Task 1: one

Role: coder, about 10 minutes.
Goal: RUN-TEST WRITE=one.txt
Check: `test -f one.txt`
Depends on: none

## Task 2: two

Role: coder, about 10 minutes.
Goal: RUN-TEST WRITE=two.txt
Check: `test -f two.txt`
Depends on: none
EOF2
(cd "$dir/repo4" && env "${settings[@]}" SCRATCHCREW_CONFIG_DIR="$dir/cfg4" "$scratchcrew" run "$dir/plan4.md") >"$dir/out7" 2>&1 || fail "the run with little memory failed: $(tail -5 "$dir/out7")"
grep -q '^[0-9:]* UTC: waiting for memory: .* MB free and .* MB of swap, of which half counts. scratchcrew run keeps 100000000 MB' "$dir/out7" || fail "no line about the memory: $(cat "$dir/out7")"
grep -q '2 of 2 tasks are merged and reviewed' "$dir/out7" || fail "the run did not finish: $(tail -5 "$dir/out7")"
first=$(grep -n -m 1 '^[0-9:]* UTC: task 1: .* ends\|^[0-9:]* UTC: task 1: .*merged' "$dir/plan4.run/log.txt" | cut -d: -f1)
second=$(grep -n '^[0-9:]* UTC: task 2: coder worker starts' "$dir/plan4.run/log.txt" | cut -d: -f1)
[ -n "$first" ] && [ -n "$second" ] && [ "$second" -gt "$first" ] || fail "task 2 started while task 1 ran: $(cat "$dir/plan4.run/log.txt")"
echo "ok: with too little free memory, scratchcrew run starts one job at a time"
