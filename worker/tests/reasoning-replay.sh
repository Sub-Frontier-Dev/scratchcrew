#!/usr/bin/env bash
# Tests what the orchestrator hears of a worker whose model server counts none of the reasoning that
# goes back, with the fake model: the line after the report of scratchcrew delegate, and the same
# line in scratchcrew workers. Run it from any folder: worker/tests/reasoning-replay.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$(realpath "$0")")/lib.sh"
start_model
printf '# Task\n\nREASONING-DROPPED: read src/UserRepository.kt five times.\n' >"$dir/task.md"
run scout "$dir/task.md" >"$dir/out.txt" 2>"$dir/err.txt" || { cat "$dir/err.txt" >&2; fail "the worker failed"; }
said="The model server of the role scout ([llm]) did not take back the earlier reasoning of the worker"
grep -qF "$said" "$dir/out.txt" || { cat "$dir/out.txt" "$dir/err.txt" >&2; fail "delegate printed no line on the dropped reasoning"; }
grep -q "decides again in each step" "$dir/out.txt" || fail "the line says not what it means"
env SCRATCHCREW_EVENTS="$dir/events.jsonl" "$scratchcrew" workers --all >"$dir/workers.txt" 2>&1
grep -qF "    $said" "$dir/workers.txt" || { cat "$dir/workers.txt" >&2; fail "scratchcrew workers shows no line"; }
grep -q "crewhand: the model server does not take back the earlier reasoning" "$dir/err.txt" || fail "the warning of crewhand is not in the error output"
echo "ok: a worker whose server drops its reasoning is told to the orchestrator"
