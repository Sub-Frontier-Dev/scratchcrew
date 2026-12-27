#!/usr/bin/env bash
# Tests the rules of scratchcrew delegate for one worker, with the fake model: the report gate, resumes, limits, notes and nudges.
# Run it from any folder: worker/tests/worker-rules.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$(realpath "$0")")/lib.sh"
start_model

printf '## Task\n\nNO-STATUS: report.\n' >"$dir/no-status.md"
out=$(run coder "$dir/no-status.md" 2>"$dir/err") || fail "the coder without a report failed: $(tail -3 "$dir/err")"
grep -q 'without a Status line' "$dir/err" || fail "the report gate did not ask again"
grep -q '^Status: done' <<<"$out" || fail "the repeated report is not the report: $out"
# A worker that makes no room of its own leaves the /tmp that it inherited, and the folder above it.
mkdir -p "$dir/inherited/tmp"
run scout "$dir/no-status.md" SCRATCHCREW_TMP="$dir/inherited/tmp" >/dev/null 2>"$dir/err" || fail "a scout with an inherited /tmp failed: $(tail -3 "$dir/err")"
[ -d "$dir/inherited/tmp" ] || fail "a worker removed a /tmp that it did not make"
# scratchcrew index follows SCRATCHCREW_INDEX itself, so with 0 it builds no index
# and needs no graph program.
out=$(cd "$dir/repo" && SCRATCHCREW_INDEX=' 0' SCRATCHCREW_GRAPH_BIN=/nonexistent "$scratchcrew" index . --build-in . 2>&1) || fail "scratchcrew index with SCRATCHCREW_INDEX=0 failed: $out"
grep -q 'turns the code index off' <<<"$out" || fail "scratchcrew index with SCRATCHCREW_INDEX=0 built an index: $out"

# A malformed tool call still leads to the report. crewhand answers the call as a tool error, and the
# model tries again in its session.
printf '## Task\n\nMALFORMED: list files.\n' >"$dir/malformed.md"
out=$(run coder "$dir/malformed.md" 2>"$dir/err") || fail "a worker with one malformed tool call failed: $(tail -3 "$dir/err")"
grep -q '^Second try' <<<"$out" || fail "the second try is not the report: $out"
! grep -q '(try 2 of 3)' "$dir/err" || fail "one malformed call took more than one new start: $(grep -i try "$dir/err")"

# A config that the harness refuses is no quick end of a model: the worker starts once, and says why.
mkdir -p "$dir/cfg-bad" && cp "$dir/cfg/token" "$dir/cfg-bad/"
printf '%s\n[worker]\ninline_output_bytes = 512\n' "$(cat "$dir/cfg/scratchcrew.toml")" >"$dir/cfg-bad/scratchcrew.toml"
! run coder "$dir/malformed.md" SCRATCHCREW_CONFIG_DIR="$dir/cfg-bad" >/dev/null 2>"$dir/err" || fail "a worker with a refused config ended well"
grep -q 'inline_bytes' "$dir/err" && ! grep -q '(try 2 of 3)' "$dir/err" || fail "a refused config started again: $(grep -i 'try\|inline' "$dir/err")"

# A malformed tool call after more than two minutes of work goes on in the same session.
printf '## Task\n\nLATE-BREAK: work, then break.\n' >"$dir/late.md"
out=$(run coder "$dir/late.md" SCRATCHCREW_QUICK_END=2 2>"$dir/err") || fail "a worker that broke late failed: $(tail -3 "$dir/err")"
grep -q '^Resumed the session' <<<"$out" || fail "the session did not go on after a late break: $out"
grep -q 'its session goes on (resume 1 of 3)' "$dir/err" || fail "no resume note: $(tail -3 "$dir/err")"

# A report that the length limit cut is no report: the worker writes it again, or fails and says that it is partial.
printf '## Task\n\nCUT-REPORT: report.\n' >"$dir/cut.md"
out=$(run coder "$dir/cut.md" SCRATCHCREW_QUICK_END=0 2>"$dir/err") || fail "a worker with a cut report failed: $(tail -3 "$dir/err")"
grep -q '^The whole report' <<<"$out" && ! grep -q 'The first half' <<<"$out" || fail "the report written again is not the report: $out"
grep -q 'no whole report, so its session goes on (resume 1 of 3)' "$dir/err" || fail "the cut report did not go back: $(tail -3 "$dir/err")"
printf '## Task\n\nCUT-REPORT CUT-ALWAYS: report.\n' >"$dir/cut-always.md"
status=0
out=$(run coder "$dir/cut-always.md" SCRATCHCREW_QUICK_END=0 RESULT="$dir/cut.json" 2>"$dir/err") || status=$?
[ "$status" = 3 ] || fail "a worker whose report stays cut ended with status $status: $(tail -3 "$dir/err")"
[ "$(grep -m 1 '^Status:' <<<"$out")" = 'Status: partial' ] && grep -q 'The first half' <<<"$out" || fail "the cut report does not say that it is partial: $out"
grep -q '"status":"partial","done":false' "$dir/cut.json" || fail "the result file does not say that the report is partial: $(cat "$dir/cut.json")"
grep -q 'the length limit of the model cut its report' "$dir/err" || fail "the worker does not say why it failed: $(tail -3 "$dir/err")"

# A worker stops only at a hard limit, and its session stays for the orchestrator.
printf '## Task\n\nPROBE-BASH: sleep 60\nPROBE-READ: x\n' >"$dir/hard.md"
status=0
run coder "$dir/hard.md" SCRATCHCREW_TIMEOUT=8 >/dev/null 2>"$dir/err" || status=$?
[ "$status" = 124 ] || fail "a worker at its hard limit ended with status $status: $(tail -3 "$dir/err")"
grep -q 'reached the hard limit of 8.*continue it with SESSION_ID=session-' "$dir/err" || fail "the hard limit does not name the session: $(tail -3 "$dir/err")"

# The orchestrator looks into a running worker, ends its hung command, and the worker goes on.
wait_for_command() { # file of the output
  workers_show "$1" 'a command runs for .*sleep 120' || fail "scratchcrew workers does not show the hung command: $(cat "$1")"
}
printf '## Task\n\nPROBE-BASH: sleep 120\nPROBE-READ: %s\n' "$dir/hard.md" >"$dir/hung.md"
run coder "$dir/hung.md" >"$dir/hung.out" 2>"$dir/hung.err" &
hung=$!
wait_for_command "$dir/workers.txt"
id=$(grep -B1 'sleep 120' "$dir/workers.txt" | grep -o '^w-[^ ]*' | head -1)
grep -q 'The last .* messages' <<<"$(env SCRATCHCREW_EVENTS="$dir/events.jsonl" "$scratchcrew" worker "$id" --messages 3)" || fail "scratchcrew worker shows no messages of $id"
grep -q 'Ended the command of .*sleep 120' <<<"$(env SCRATCHCREW_EVENTS="$dir/events.jsonl" "$scratchcrew" worker "$id" --end-command)" || fail "the hung command did not end"
wait "$hung" || fail "the worker with the ended command failed: $(tail -3 "$dir/hung.err")"
grep -q '^Status: done' "$dir/hung.out" || fail "the worker did not go on after its command ended: $(cat "$dir/hung.out")"
# A note of the orchestrator stops the turn, and the same session goes on with the note.
printf '## Task\n\nNOTE-WAIT: wait for a note.\n' >"$dir/note.md"
run coder "$dir/note.md" >"$dir/note.out" 2>"$dir/note.err" &
noted=$!
wait_for_command "$dir/workers.txt"
id=$(grep -B1 'sleep 120' "$dir/workers.txt" | grep -o '^w-[^ ]*' | head -1)
grep -q 'goes on with the note' <<<"$(env SCRATCHCREW_EVENTS="$dir/events.jsonl" "$scratchcrew" worker "$id" --note "SCRATCHCREW-NOTE-TEST: stop waiting")" || fail "the note was not given"
wait "$noted" || fail "the worker with a note failed: $(tail -3 "$dir/note.err")"
grep -q '^Got the note: .*SCRATCHCREW-NOTE-TEST' "$dir/note.out" || fail "the session did not go on with the note: $(cat "$dir/note.out")"
grep -q 'its session goes on (resume 1 of 3)' "$dir/note.err" || fail "the note did not continue the session: $(tail -3 "$dir/note.err")"

# A tool call written as text in single quotes gets the nudge, and the report is kept.
printf '## Task\n\nSINGLE-QUOTE-CALL: list files.\n' >"$dir/single.md"
out=$(run coder "$dir/single.md" 2>"$dir/err") || fail "a tool call in single quotes ended the worker: $(tail -3 "$dir/err")"
grep -q 'wrote a tool call as text (nudge 1 of 2)' "$dir/err" || fail "no nudge for a tool call in single quotes"
grep -q '^Status: done' <<<"$out" || fail "the report after the nudge is not the report: $out"

# A worker with the code index does not start without the graph program, and says how to get it.
status=0
run coder "$dir/hard.md" SCRATCHCREW_INDEX=1 SCRATCHCREW_GRAPH_BIN="$dir/no-graph-program" >/dev/null 2>"$dir/err" || status=$?
[ "$status" != 0 ] || fail "a worker with the code index started without the graph program"
grep -q 'scratchcrew graph install' "$dir/err" || fail "no way to install the graph program is named: $(tail -3 "$dir/err")"
grep -q 'harness reviews\|worker ended' "$dir/err" && fail "a worker ran without the graph program: $(tail -3 "$dir/err")"

# An update of scratchcrew while a worker runs does not break the worker, whose hooks and steps start scratchcrew again.
mkdir -p "$dir/bin" && cp "$scratchcrew" "$dir/bin/scratchcrew"
printf '## Task\n\nREVIEW-LOOP: add a count.\n' >"$dir/update.md"
(cd "$dir/repo" && env FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 REVIEW=1 \
  SCRATCHCREW_WORKTREES="$dir/worktrees" SCRATCHCREW_EVENTS="$dir/events.jsonl" "$dir/bin/scratchcrew" delegate coder "$dir/update.md") >"$dir/update.out" 2>"$dir/update.err" &
updated=$!
for _ in $(seq 1 100); do grep -q '^worktree: ' "$dir/update.out" && break; sleep 0.05; done
cp "$scratchcrew" "$dir/bin/new" && mv "$dir/bin/new" "$dir/bin/scratchcrew"
wait "$updated" || fail "an update of scratchcrew broke the running worker: $(tail -3 "$dir/update.err")"
grep -q '^Review 2 of the task-reviewer: ship' "$dir/update.out" || fail "the worker gave no reviewed report after scratchcrew changed: $(cat "$dir/update.out" "$dir/update.err")"

# A worker that a signal stops leaves no process, no run folder and no room. Its work tree stays.
mkdir -p "$dir/tmp"
run coder "$dir/hung.md" TMPDIR="$dir/tmp" SCRATCHCREW_CACHE_DIR="$dir/cache" >"$dir/stop.out" 2>"$dir/stop.err" &
wait_for_command "$dir/workers.txt"
pid=$(tail -n 1 "$dir/events.jsonl" | sed -n 's/.*"event":"start".*"pid":\([0-9]*\).*/\1/p')
[ -n "$(ls "$dir/cache/rooms")" ] || fail "the worker has no room"
kill "$pid"
stopped=0; wait $! || stopped=$?
[ "$stopped" = 143 ] || fail "a stopped worker ended with status $stopped"
[ -z "$(find "$dir/tmp" "$dir/cache/rooms" -mindepth 1 -maxdepth 1 -name 'scratchcrew-run*' -o -name 'coder-*')" ] || fail "a stopped worker left files: $(ls "$dir/tmp" "$dir/cache/rooms")"
! grep -q 'a command runs' <<<"$(env SCRATCHCREW_EVENTS="$dir/events.jsonl" "$scratchcrew" workers)" || fail "a command of the stopped worker still runs"
[ -d "$(sed -n 's/^worktree: //p' "$dir/stop.out")" ] || fail "the work tree of the stopped worker is gone"

# A worker in a long call is quiet and names the call. Only a worker whose processes are gone without an end is lost.
printf '## Task\n\nPROBE-BASH: sleep 30\nPROBE-READ: %s\n' "$dir/hard.md" >"$dir/quiet.md"
set -m
run coder "$dir/quiet.md" TMPDIR="$dir/tmp" SCRATCHCREW_CACHE_DIR="$dir/cache" >/dev/null 2>"$dir/quiet.err" &
quiet=$!
set +m
SCRATCHCREW_QUIET=1 workers_show "$dir/quiet.txt" '^w-[^ ]*  coder  .*  quiet [0-9]* min in a call of bash (sleep 30), ' || fail "a worker in a long call is not quiet: $(cat "$dir/quiet.txt")"
id=$(grep '^w-.*  quiet .*sleep 30' "$dir/quiet.txt" | grep -o '^w-[^ ]*' | head -1)
kill -KILL -- "-$quiet"
{ wait "$quiet" || true; } 2>/dev/null
SCRATCHCREW_QUIET=1 workers_show "$dir/lost.txt" "^$id  coder  .*  lost " || fail "a worker whose processes are gone is not lost: $(cat "$dir/lost.txt")"

printf '## Task\n\nCONTEXT-NOTE: read a file.\n' >"$dir/context.md"
out=$(run coder "$dir/context.md" 2>"$dir/err") || fail "the coder with a full context failed: $(tail -3 "$dir/err")"
grep -q 'Context note: 60% of your context window is in use' <<<"$out" || fail "no context note: $out"
grep -q '^scratchcrew-usage: role=coder requests=2 input=60010 ' "$dir/err" || fail "wrong token count: $(grep scratchcrew-usage "$dir/err")"
echo "ok: the report gate, the resumes, the cut report, the hard limit, the inspection, the notes, the nudge, the context note, the stop without the graph program, an update of scratchcrew during a run, the end at a signal, and the quiet and lost states work"
