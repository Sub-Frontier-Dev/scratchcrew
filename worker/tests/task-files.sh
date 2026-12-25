#!/usr/bin/env bash
# Tests the files that a task names against the view of its worker, with real workers of crewhand
# and the fake model: the reviewer of a change sees the files of the task of its worker and no more,
# and a task that names a file that the worker cannot see does not start.
# Run it from any folder: worker/tests/task-files.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=sandbox-lib.sh
. "$(dirname "$(realpath "$0")")/sandbox-lib.sh"

start_model_server "$dir/log.jsonl"
touch "$dir/log.jsonl"
mkdir -p "$dir/cfg" "$fake/repo/src" "$fake/run"
printf 'worker_dir = "%s"\n[llm]\nbase_url = "http://127.0.0.1:%s/v1"\napi_key_env = "FAKE_KEY"\n' "$(dirname "$here")" "$port" >"$dir/cfg/scratchcrew.toml"
echo test-token >"$dir/cfg/token"
echo 'class A' >"$fake/repo/src/A.kt"
git -C "$fake/repo" init -q
git -C "$fake/repo" add .
git -C "$fake/repo" -c user.name=test -c user.email=test@localhost commit -qm start
delegate() { # role, task file, more settings
  local role=$1 task=$2
  shift 2
  (cd "$fake/repo" && env -u SCRATCHCREW_SANDBOX_HOME HOME="$fake" FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" \
    SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS=none "$@" "$scratchcrew" delegate "$role" "$task")
}

# The reviewer of the review loop reads the bug report beside the task file of the coder, as the
# coder does. The report of the coder names a key of the home folder, which stays hidden.
echo SPEC-OF-THE-TASK >"$fake/run/bug-report.md"
# shellcheck disable=SC2016 # $HOME is for the shell of the worker
printf '## Task\n\nThe bug report is %s.\nPROBE-BASH: echo "class B" >src/B.kt; cat %s; cat "$HOME/.ssh/id_ed25519"; echo probe-ran\nPROBE-READ: %s\n' \
  "$fake/run/bug-report.md" "$fake/run/bug-report.md" "$fake/run/bug-report.md" >"$fake/run/task.md"
out=$(delegate coder "$fake/run/task.md" REVIEW=1 2>"$dir/err") || fail "the coder with a review failed: $(tail -3 "$dir/err")"
grep -q 'review 1 of 2' "$dir/err" || fail "no review ran: $(tail -3 "$dir/err")"
# The note of the reviewer names the key that the report names, and not the bug report.
note=$(grep -o 'sandbox hides these paths[^`]*' <<<"$(grep -F '# Review of one task' "$dir/log.jsonl")")
grep -qF "$fake/.ssh/id_ed25519" <<<"$note" || fail "the reviewer got no note on the hidden key of the report: $note"
! grep -qF bug-report.md <<<"$note" || fail "the reviewer cannot see the bug report of the task: $note"
# The answers of the reviewer alone, since its task quotes the report of the coder.
answers=$(python3 -Ic 'import json, sys; [print(r["answer"].get("content", "")) for r in map(json.loads, sys.stdin) if "# Review of one task" in r.get("user", "")]' <"$dir/log.jsonl")
grep -q 'Bash: SPEC-OF-THE-TASK' <<<"$answers" || fail "a command of the reviewer cannot read the bug report: $answers"
grep -q 'Read: .*SPEC-OF-THE-TASK' <<<"$answers" || fail "the file tool of the reviewer cannot read the bug report: $answers"
! grep -q SECRET-KEY "$dir/log.jsonl" || fail "a worker read the key that the report names"
! grep -q SECRET-KEY <<<"$out" || fail "the report holds the key"
echo "ok: the reviewer sees the files beside the task of its worker, and not a path of the report"

# A task file whose named file exists and is hidden does not start: the caller hears each path, and
# the model gets no request. A link counts by its target.
mkdir -p "$fake/reference" && echo REF-SOURCE >"$fake/reference/README.md"
ln -s "$fake/.ssh/id_ed25519" "$fake/run/key-link"
for named in "$fake/reference/README.md" "$fake/run/key-link"; do
  printf '## Task\n\nRead %s first.\nPROBE-BASH: echo probe-ran\nPROBE-READ: %s\n' "$named" "$fake/repo/src/A.kt" >"$fake/run/hidden.md"
  requests=$(wc -l <"$dir/log.jsonl")
  status=0
  delegate coder "$fake/run/hidden.md" >"$dir/out" 2>"$dir/err" || status=$?
  [ "$status" = 2 ] || fail "a task that names the hidden $named started, with status $status: $(tail -3 "$dir/err")"
  grep -qxF "$(realpath "$named")" "$dir/err" || fail "the refusal does not name $named: $(cat "$dir/err")"
  [ "$(wc -l <"$dir/log.jsonl")" = "$requests" ] || fail "the model got a request for a task that names $named"
done
echo "ok: a task that names a hidden file does not start, and the caller hears the path"

# A named file that does not exist yet, such as one to write, is no reason to stop. The read
# setting shows a hidden folder, and the task starts.
printf '## Task\n\nWrite the notes to %s.\nPROBE-BASH: echo probe-ran\nPROBE-READ: %s\n' "$fake/reference/new-notes.md" "$fake/repo/src/A.kt" >"$fake/run/new.md"
out=$(delegate coder "$fake/run/new.md" 2>"$dir/err") || fail "a task that names a new file did not start: $(tail -3 "$dir/err")"
grep -q probe-ran <<<"$out" || fail "the worker of a task with a new file did not work: $out"
printf '## Task\n\nRead the source in %s.\nPROBE-BASH: cat %s; echo done\nPROBE-READ: %s\n' "$fake/reference" "$fake/reference/README.md" "$fake/repo/src/A.kt" >"$fake/run/ref.md"
out=$(delegate coder "$fake/run/ref.md" SCRATCHCREW_SANDBOX_READ="$fake/reference" 2>"$dir/err") || fail "the coder failed: $(tail -3 "$dir/err")"
grep -q REF-SOURCE <<<"$out" || fail "the folder of the read setting does not reach the command: $out"
echo "ok: a new file and a folder of the read setting start the task"
