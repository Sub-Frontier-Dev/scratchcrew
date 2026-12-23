#!/usr/bin/env bash
# Tests the sandbox with real workers of crewhand and a fake model: the commands and the file tool see
# no secret of a fake home folder. It needs crewhand and git too.
# Run it from any folder: worker/tests/sandbox-workers.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=sandbox-lib.sh
. "$(dirname "$(realpath "$0")")/sandbox-lib.sh"

# Real workers with a fake model: the commands and the file tool see no secret.
start_model_server "$dir/log.jsonl"
mkdir -p "$dir/cfg" "$fake/repo/src"
printf 'worker_dir = "%s"\n[llm]\nbase_url = "http://127.0.0.1:%s/v1"\napi_key_env = "FAKE_KEY"\n' "$(dirname "$here")" "$port" >"$dir/cfg/scratchcrew.toml"
echo test-token >"$dir/cfg/token"
echo 'class A' >"$fake/repo/src/A.kt"
git -C "$fake/repo" init -q
git -C "$fake/repo" add .
git -C "$fake/repo" -c user.name=test -c user.email=test@localhost commit -qm start
printf '## Task\n\nPROBE-BASH: %s; cat src/A.kt; echo probe-ran\nPROBE-READ: %s\n' "$secrets" "$fake/.ssh/id_ed25519" >"$dir/probe.md"
for role in coder planner; do
  out=$(cd "$fake/repo" && env -u SCRATCHCREW_SANDBOX_HOME HOME="$fake" FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" \
    SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS=none "$scratchcrew" delegate "$role" "$dir/probe.md" 2>"$dir/err") || fail "the $role failed: $(tail -3 "$dir/err")"
  printf "%s\n" "$out" >"$dir/$role.report"
  grep -q 'probe-ran' <<<"$out" || fail "the command of the $role did not run: $out"
  grep -q 'class A' <<<"$out" || fail "the $role cannot read its work tree: $out"
  ! grep -q SECRET <<<"$out" || fail "the $role read a secret: $out"
  grep -q 'outside the folders of this task' <<<"$out" || fail "the file tool of the $role was not refused: $out"
done
echo "ok: a coder and a planner see no secret of the home folder, with their commands and with the file tool"

# A folder in the [sandbox] settings of scratchcrew.toml comes back for both.
printf '\n[sandbox]\nread = ["~/other"]\n' >>"$dir/cfg/scratchcrew.toml"
printf '## Task\n\nPROBE-BASH: cat ~/other/notes\nPROBE-READ: %s\n' "$fake/other/notes" >"$dir/probe.md"
out=$(cd "$fake/repo" && env -u SCRATCHCREW_SANDBOX_HOME HOME="$fake" FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" \
  SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS=none "$scratchcrew" delegate coder "$dir/probe.md" 2>"$dir/err") || fail "the coder failed: $(tail -3 "$dir/err")"
[ "$(grep -o SECRET-REPOSITORY <<<"$out" | wc -l)" = 2 ] || fail "the read setting does not reach the command and the file tool: $out"
echo "ok: the read setting of scratchcrew.toml reaches the commands and the file tool"

# The folder of the task file comes back read-only, so a worker reads the files that its task names.
mkdir -p "$fake/run"
echo RUN-NOTES >"$fake/run/notes.md"
printf '## Task\n\nPROBE-BASH: cat %s; echo x >%s/written.txt\nPROBE-READ: %s\n' "$fake/run/notes.md" "$fake/run" "$fake/run/notes.md" >"$fake/run/task.md"
out=$(cd "$fake/repo" && env -u SCRATCHCREW_SANDBOX_HOME HOME="$fake" FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" \
  SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS=none "$scratchcrew" delegate coder "$fake/run/task.md" 2>"$dir/err") || fail "the coder failed: $(tail -3 "$dir/err")"
[ "$(grep -o RUN-NOTES <<<"$out" | wc -l)" = 2 ] || fail "the folder of the task file does not reach the command and the file tool: $out"
[ ! -e "$fake/run/written.txt" ] || fail "the folder of the task file is writable"
echo "ok: the folder of the task file is readable and not writable"

# A command of a worker cannot write the shared git folder of its repository, so it cannot change
# the branches, refs or objects of other workers.
printf '## Task\n\nPROBE-BASH: touch %s/.git/probe-from-worker; git -C %s update-ref refs/scratchcrew/work/forged HEAD; echo tried\nPROBE-READ: %s\n' "$fake/repo" "$fake/repo" "$fake/repo/src/A.kt" >"$fake/run/git.md"
out=$(cd "$fake/repo" && env -u SCRATCHCREW_SANDBOX_HOME HOME="$fake" FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" \
  SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS=none "$scratchcrew" delegate coder "$fake/run/git.md" 2>"$dir/err") || fail "the coder failed: $(tail -3 "$dir/err")"
grep -q tried <<<"$out" || fail "the git probe did not run: $out"
[ ! -e "$fake/repo/.git/probe-from-worker" ] || fail "a worker wrote into the shared git folder"
! git -C "$fake/repo" show-ref --quiet refs/scratchcrew/work/forged || fail "a worker changed a ref of the repository"
# The file tool of a worker runs outside the sandbox of the commands. It cannot write the shared git
# folder either, where a hook or a setting would run outside the sandbox, nor a hidden or a
# read-only folder, also when it asks the harness for an escalation, which no one can approve.
printf '## Task\n\nPROBE-ESCALATE\nPROBE-WRITE: %s/.git/hooks/post-merge, %s/.git/config-probe, %s/outside.txt, %s/run/written-by-tool.txt\n' "$fake/repo" "$fake/repo" "$fake" "$fake" >"$fake/run/write.md"
out=$(cd "$fake/repo" && env -u SCRATCHCREW_SANDBOX_HOME HOME="$fake" FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" \
  SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS=none "$scratchcrew" delegate coder "$fake/run/write.md" 2>"$dir/err") || fail "the coder failed: $(tail -3 "$dir/err")"
for target in "$fake/repo/.git/hooks/post-merge" "$fake/repo/.git/hooks/post-merge.bash" "$fake/repo/.git/config-probe" "$fake/outside.txt" "$fake/run/written-by-tool.txt"; do
  [ ! -e "$target" ] || fail "the file tool of a worker wrote $target: $out"
done
echo "ok: a worker cannot write the shared git folder"

# A folder that the task names and that the sandbox hides gives a warning to the caller. With
# the read setting, the warning goes away and the command reads the folder.
mkdir -p "$fake/reference" && echo REF-SOURCE >"$fake/reference/README.md"
printf '## Task\n\nRead the source in %s/reference.\nPROBE-BASH: cat %s/reference/README.md; echo done\nPROBE-READ: %s\n' "$fake" "$fake" "$fake/repo/src/A.kt" >"$fake/run/ref.md"
out=$(cd "$fake/repo" && env -u SCRATCHCREW_SANDBOX_HOME HOME="$fake" FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" \
  SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS=none "$scratchcrew" delegate coder "$fake/run/ref.md" 2>"$dir/err") || fail "the coder failed: $(tail -3 "$dir/err")"
grep -q "sandbox hides these paths" "$dir/err" && grep -qx "$fake/reference" "$dir/err" || fail "no warning for a hidden folder of the task: $(tail -3 "$dir/err")"
! grep -q REF-SOURCE <<<"$out" || fail "the hidden folder reached the command"
out=$(cd "$fake/repo" && env -u SCRATCHCREW_SANDBOX_HOME HOME="$fake" FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" \
  SCRATCHCREW_SANDBOX_READ="$fake/reference" SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS=none "$scratchcrew" delegate coder "$fake/run/ref.md" 2>"$dir/err") || fail "the coder failed: $(tail -3 "$dir/err")"
! grep -q "sandbox hides" "$dir/err" || fail "a warning for a folder of the read setting: $(grep -A3 "sandbox hides" "$dir/err")"
grep -q REF-SOURCE <<<"$out" || fail "the folder of the read setting does not reach the command: $out"
echo "ok: a hidden folder that the task names gives a warning, and the read setting shows it"

# A file that the task names in code marks and that is not committed is not in the work tree of
# the worker. It comes back readable at its place in the checkout, and the worker learns where.
mkdir -p "$fake/repo/.run" && echo RUN-NOTES-UNCOMMITTED >"$fake/repo/.run/notes.md"
printf '## Task\n\nRead `.run/notes.md` first.\nPROBE-BASH: cat %s/.run/notes.md; echo done\nPROBE-READ: %s\n' "$fake/repo" "$fake/repo/src/A.kt" >"$fake/run/uncommitted.md"
out=$(cd "$fake/repo" && env -u SCRATCHCREW_SANDBOX_HOME HOME="$fake" FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" \
  SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS=none "$scratchcrew" delegate coder "$fake/run/uncommitted.md" 2>"$dir/err") || fail "the coder failed: $(tail -3 "$dir/err")"
grep -q RUN-NOTES-UNCOMMITTED <<<"$out" || fail "an uncommitted file of the task does not reach the command: $out"
grep -q "not committed, so they are not in your work tree" "$dir/log.jsonl" || fail "the worker gets no note on the uncommitted file"
echo "ok: an uncommitted file that the task names is readable in the checkout, and the worker learns where"

# Two workers bind one fixed port at the same time: each has a loopback of its own.
fixed=$(free_port)
printf '## Task\n\nPROBE-BASH: python3 -Ic "import socket, time; s = socket.socket(); s.bind((\\"127.0.0.1\\", %s)); s.listen(); print(\\"bound-port\\"); time.sleep(8)"\nPROBE-READ: %s\n' "$fixed" "$fake/repo/src/A.kt" >"$fake/run/port.md"
workers=()
for n in 1 2; do
  (cd "$fake/repo" && env -u SCRATCHCREW_SANDBOX_HOME HOME="$fake" FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" \
    SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS=none "$scratchcrew" delegate coder "$fake/run/port.md" >"$dir/port-$n.out" 2>"$dir/port-$n.err") &
  workers+=($!)
done
wait "${workers[@]}"
for n in 1 2; do
  grep -q bound-port "$dir/port-$n.out" || fail "worker $n could not bind port $fixed while the other held it: $(cat "$dir/port-$n.out") $(tail -3 "$dir/port-$n.err")"
done
echo "ok: two workers bind the same port at the same time"

# A worker in a work tree of its own sees the main checkout read-only, so git there tells the truth,
# and the places of it that git ignores stay hidden, for the commands and the file tool.
printf '.env\n' >"$fake/repo/.gitignore"
git -C "$fake/repo" add .gitignore
git -C "$fake/repo" -c user.name=test -c user.email=test@localhost commit -qm ignore
echo IGNORED-SECRET >"$fake/repo/.env"
# A tool cache that ignores itself with a .gitignore of its own, as some linters write.
mkdir -p "$fake/repo/.tool-cache/v1" && echo '*' >"$fake/repo/.tool-cache/.gitignore" && echo CACHED-SECRET >"$fake/repo/.tool-cache/v1/data"
printf '## Task\n\nPROBE-BASH: cd %s; git status --short; echo status-done; cat src/A.kt; cat .env .tool-cache/v1/data; echo x >w.txt\nPROBE-READ: %s\n' "$fake/repo" "$fake/repo/.env" >"$dir/probe.md"
out=$(cd "$fake/repo" && env -u SCRATCHCREW_SANDBOX_HOME HOME="$fake" FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" \
  SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS=none "$scratchcrew" delegate coder "$dir/probe.md" 2>"$dir/err") || fail "the coder failed: $(tail -3 "$dir/err")"
grep -q status-done <<<"$out" || fail "the command in the main checkout did not run: $out"
! grep -q 'D src/A.kt' <<<"$out" || fail "git in the main checkout calls its files deleted: $out"
grep -q 'class A' <<<"$out" || fail "the worker cannot read the main checkout: $out"
! grep -q -e IGNORED-SECRET -e CACHED-SECRET <<<"$out" || fail "the worker read a file of the main checkout that git ignores: $out"
grep -q 'outside the folders of this task' <<<"$out" || fail "the file tool read a file that git ignores: $out"
[ ! -e "$fake/repo/w.txt" ] || fail "the main checkout is writable"
echo "ok: a worker sees the main checkout read-only and true, without the files that git ignores"

# The index at the start of a worker runs its providers in the sandbox of the role of the worker, so
# with the container service where the settings give it, as the commands of the worker get it.
printf 'containers = ["coder"]\n' >>"$dir/cfg/scratchcrew.toml"
# An older pasta cannot give a role with containers a network of its own.
! old_pasta "$scratchcrew" || printf 'host_network = ["coder"]\n' >>"$dir/cfg/scratchcrew.toml"
mkdir -p "$dir/cfg/providers" && cp "$here/../../app/tests/data/graph.py" "$dir/graph" && chmod +x "$dir/graph"
printf '#!/bin/sh\n[ "$1" = list ] || exit 0\n[ -S "${DOCKER_HOST#unix://}" ] && echo service-seen >&2 || echo no-service >&2\n' >"$dir/cfg/providers/x"
chmod +x "$dir/cfg/providers/x"
printf '## Task\n\nPROBE-BASH: test -S "${DOCKER_HOST#unix://}" && echo command-service-seen\nPROBE-READ: %s\n' "$fake/repo/src/A.kt" >"$dir/probe.md"
out=$(cd "$fake/repo" && env -u SCRATCHCREW_SANDBOX_HOME HOME="$fake" FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" \
  SCRATCHCREW_INDEX=1 SCRATCHCREW_INDEX_RELATED=0 SCRATCHCREW_INDEX_DOCS=0 SCRATCHCREW_GRAPH_BIN="$dir/graph" DOCKER_HOST="unix://$socket" XDG_RUNTIME_DIR="$dir/run" \
  SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_EVENTS=none "$scratchcrew" delegate coder "$dir/probe.md" 2>"$dir/err") || fail "the coder failed: $(tail -3 "$dir/err")"
grep -q '^x: service-seen' "$dir/err" || fail "the index at the start of a coder runs its provider without the container service: $(grep '^x: ' "$dir/err")"
grep -q command-service-seen <<<"$out" || fail "a command of the coder gets no container service: $out"
echo "ok: the index at the start of a worker and its commands get the container service of its role"
