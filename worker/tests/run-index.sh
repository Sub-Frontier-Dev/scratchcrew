#!/usr/bin/env bash
# Tests that "scratchcrew run" goes on while the code index of the repository is built again after a merge.
# Run it from any folder: worker/tests/run-index.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=run-lib.sh
. "$(dirname "$(realpath "$0")")/run-lib.sh"

# A graph program that takes long for the index of the repository itself, and no time for a work tree.
cp "$here/../../app/tests/data/graph.py" "$dir/graph.py"
cat >"$dir/graph" <<EOG
#!/bin/sh
# Only a call of one tool reads its input here. Each other start goes to the program as it is.
[ "\$1" = cli ] || exec python3 "$dir/graph.py" "\$@"
input=\$(cat)
if [ "\$3" = index_repository ] && printf %s "\$input" | grep -q '"repo_path": *"$dir/repo"'; then
  date +%s >>"$dir/slow-index"
  sleep 8
fi
printf %s "\$input" | exec python3 "$dir/graph.py" "\$@"
EOG
chmod +x "$dir/graph"
indexed=(SCRATCHCREW_INDEX=1 SCRATCHCREW_INDEX_RELATED=0 SCRATCHCREW_INDEX_DOCS=0 SCRATCHCREW_BUILD=0 SCRATCHCREW_INDEX_MEMORY_MB=0 SCRATCHCREW_GRAPH_BIN="$dir/graph")

# Task 1 merges a build file, which asks for a new index of the repository. Task 2 can start after that merge.
new_repo "$dir/repo"
cat >"$dir/plan.md" <<'EOF1'
# Plan

## Task 1: base

Role: senior, size S.
Goal: RUN-TEST WRITE=requirements.txt
Check: `test -f requirements.txt`
Depends on: none

## Task 2: next

Role: senior, size S.
Goal: RUN-TEST WRITE=next.txt
Check: `test -f next.txt`
Depends on: 1
EOF1
(cd "$dir/repo" && env "${settings[@]}" "${indexed[@]}" "$scratchcrew" run "${quick[@]}" "$dir/plan.md") >"$dir/out" 2>&1 || fail "the run failed: $(tail -5 "$dir/out")"
log="$dir/plan.run/log.txt"
grep -q '2 of 2 tasks are merged' "$dir/out" || fail "the run did not merge both tasks: $(tail -5 "$dir/out")"
[ -s "$dir/slow-index" ] || fail "the merge of a build file asked for no new index of the repository: $(cat "$log")"
built=$(grep -n 'index: a merge can bring other libraries, so the code index was built again' "$log" | head -1 | cut -d: -f1)
[ -n "$built" ] || fail "the run ended without the result of the new index in its log: $(cat "$log")"
started=$(grep -n 'task 2: .*worker starts' "$log" | head -1 | cut -d: -f1)
[ -n "$started" ] || fail "task 2 started no worker: $(cat "$log")"
[ "$started" -lt "$built" ] || fail "the worker of task 2 waited for the new index: $(cat "$log")"
echo "ok: a worker starts while the index of the repository is built again, and the run ends after the result is in its log"
