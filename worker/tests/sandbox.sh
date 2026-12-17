#!/usr/bin/env bash
# Tests the wrapper bwrap-keep-tmp of the sandbox of the commands alone, with a fake home folder.
# Run it from any folder: worker/tests/sandbox.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=sandbox-lib.sh
. "$(dirname "$(realpath "$0")")/sandbox-lib.sh"

# An older pasta cannot forward the ports of containers, so a command with the container socket gets
# no own network. The rules of the socket are the same on the network of the computer.
if grep -q 'Update the package passt' <<<"$(box reads true DOCKER_HOST="unix://$socket" SCRATCHCREW_SANDBOX_CONTAINERS=1)"; then
  echo "note: this pasta is old, so the sandbox is tested on the network of the computer"
  export SCRATCHCREW_SANDBOX_HOST_NETWORK=1
fi

out=$(box writes "$secrets")
# bwrap is the first process of the namespace of the command, so its environment is open to it too.
! grep -q SECRET-SCRATCHCREW <<<"$(box writes 'tr "\0" "\n" </proc/1/environ' SCRATCHCREW_TOKEN=SECRET-SCRATCHCREW)" || fail "a command reads SCRATCHCREW_TOKEN in /proc/1/environ"
! grep -q SECRET <<<"$out" || fail "a worker that writes reads a secret: $out"
out=$(box writes '"$HOME"/.sdkman/candidates/java/bin/java; cat ~/.config/scratchcrew/scratchcrew.toml; echo cached >~/.cache/scratchcrew/workers/gradle/probe; echo lost >~/.bashrc; echo x >/var/tmp/probe && echo var-tmp-writable')
grep -q java-runs <<<"$out" || fail "a worker cannot run a toolchain: $out"
grep -q 'gpu = "auto"' <<<"$out" || fail "a worker cannot read scratchcrew.toml: $out"
grep -q cached "$fake/.cache/scratchcrew/workers/gradle/probe" 2>/dev/null || fail "a worker cannot write the shared Gradle cache: $out"
[ ! -e "$fake/.bashrc" ] || fail "a worker wrote into the real home folder"
# The hooks of the user run outside the sandbox, so no command may change them or the settings.
mkdir -p "$fake/.config/scratchcrew/hooks" && printf '#!/bin/sh\n' >"$fake/.config/scratchcrew/hooks/tell"
for shown in 1 0; do box writes 'echo changed >>~/.config/scratchcrew/scratchcrew.toml; echo changed >>~/.config/scratchcrew/hooks/tell' SCRATCHCREW_SANDBOX_HOME=$shown >/dev/null; done
! grep -q changed "$fake/.config/scratchcrew/scratchcrew.toml" "$fake/.config/scratchcrew/hooks/tell" || fail "a command changed the settings or a hook of the user"
grep -q var-tmp-writable <<<"$out" || fail "a worker that writes cannot write /var/tmp: $out"
[ ! -e /var/tmp/probe ] || fail "a worker wrote into the /var/tmp of the computer"
# No command can swap a folder that a later command gets mounted for a link to a hidden one: its
# /tmp holds none of them, and the rooms of the other workers stay hidden.
box writes 'for f in .home .var-tmp; do mv /tmp/$f /tmp/old$f; ln -s "$HOME" /tmp/$f; done' >/dev/null
out=$(box writes "$secrets; cat /var/tmp/.ssh/id_ed25519; echo p >~/.ssh/proof; ls ~/.cache/scratchcrew/rooms")
! grep -q "SECRET\|${tmp%/tmp}" <<<"$out" && [ ! -e "$fake/.ssh/proof" ] || fail "a command reaches a hidden folder through a link or another room: $out"
# A /tmp that lies in a writable folder, or is no folder tmp of a room, runs no command.
mkdir -p "$fake/.cache/scratchcrew/workers/old/tmp"
for bad in "$fake/.cache/scratchcrew/workers/old/tmp" "$fake/.cache/scratchcrew/workers"; do
  ! grep -q '^ran$' <<<"$(box writes 'echo ran' SCRATCHCREW_TMP="$bad")" || fail "a command runs with the /tmp $bad"
done

mkdir -p "$tmp/crewhand-out" && echo kept-output >"$tmp/crewhand-out/out-0001.txt"
out=$(box reads_kept "cat /tmp/crewhand-out/out-0001.txt; echo s >/tmp/s && echo scratch")
grep -q kept-output <<<"$out" || fail "a worker that reads cannot read its kept outputs at /tmp/crewhand-out: $out"
grep -q scratch <<<"$out" || fail "a worker that reads with kept outputs cannot write a scratch file: $out"
rm -r "$tmp/crewhand-out"

out=$(box binds_only "$secrets; touch ~/x && echo wrote-home")
! grep -q 'SECRET\|wrote-home' <<<"$out" || fail "a profile without a /tmp of its own gets no hiding: $out"
probe=$(mktemp /tmp/scratchcrew-sandbox-probe.XXXXXX)
out=$(box reads_old "cat $probe && echo saw-tmp" SCRATCHCREW_SANDBOX_HOME=0)
rm -f "$probe"
! grep -q saw-tmp <<<"$out" || fail "a worker that reads sees the /tmp of the computer with hide_home off: $out"
out=$(box reads "touch \$XDG_RUNTIME_DIR/libpod/x && echo libpod-written; echo container=\${CONTAINER_HOST:-none}" DOCKER_HOST="unix://$socket" SCRATCHCREW_SANDBOX_CONTAINERS=1)
! grep -q libpod-written <<<"$out" && [ ! -e "${tmp%/tmp}/libpod" ] || fail "a worker that reads keeps a folder of podman: $out"

# A worker that only reads, with the profile of crewhand, which gives each command a /tmp, and with the
# older profile without it. Neither may write its work, its home or the shared caches.
for kind in reads reads_old; do
  probe=$(mktemp /tmp/scratchcrew-sandbox-probe.XXXXXX)
  out=$(box $kind "$secrets; cat a.txt; cat $probe && echo saw-tmp; touch a.txt && echo wrote-work; touch ~/x && echo wrote-home; touch ~/.cache/scratchcrew/workers/gradle/x && echo wrote-cache; echo s >/tmp/scratch && cat /tmp/scratch >/dev/null && echo wrote-scratch")
  rm -f "$probe"
  grep -q wrote-scratch <<<"$out" || fail "$kind: a worker that reads cannot write a scratch file in its /tmp: $out"
  ! grep -q kept-scratch <<<"$(box $kind "cat /tmp/scratch && echo kept-scratch" 2>/dev/null)" || fail "$kind: a scratch file of a worker that reads outlived its command"
  ! grep -q SECRET <<<"$out" || fail "$kind: a worker that reads reads a secret: $out"
  grep -q work-file <<<"$out" || fail "$kind: a worker that reads cannot read its work: $out"
  ! grep -q 'saw-tmp\|wrote-work\|wrote-home\|wrote-cache' <<<"$out" || fail "$kind: a worker that reads sees /tmp or writes: $out"
done

list=$(cd "$fake/work" && HOME="$fake" XDG_RUNTIME_DIR="$dir/run" SCRATCHCREW_SANDBOX_OWN="$fake/work" "$wrapper" --list)
grep -qx "hide	$fake" <<<"$list" || fail "the list does not hide the home folder: $list"
grep -qx "read	$fake/.sdkman" <<<"$list" || fail "the list does not name the toolchain: $list"
out=$(cd "$fake/work" && env -u SCRATCHCREW_SANDBOX_BIN HOME="$fake" "$wrapper" --ro-bind / / -- echo ran-without-view 2>&1) || true
! grep -q ran-without-view <<<"$out" || fail "the wrapper runs a command without the view of the sandbox: $out"
# A command that cannot start ends with 126, whatever the reason: no scratchcrew program, or settings that
# cannot be read.
for case in "SCRATCHCREW_SANDBOX_BIN=$dir/no-scratchcrew" "SCRATCHCREW_SANDBOX_SETTINGS=$dir/no-settings.json"; do
  status=0
  (cd "$fake/work" && env HOME="$fake" "$case" "$wrapper" --ro-bind / / --tmpfs /tmp -- true) >/dev/null 2>&1 || status=$?
  [ "$status" = 126 ] || fail "the wrapper ends with $status, not 126, with $case"
done
! grep -q '\.ssh\|/\.scratchcrew\b\|token' <<<"$list" || fail "the list names a secret: $list"

# The socket of the container service comes in only on request.
check='test -S '$socket' && echo socket-seen; echo "docker=${DOCKER_HOST:-none} container=${CONTAINER_HOST:-none}"'
out=$(box writes "$check" DOCKER_HOST="unix://$socket")
! grep -q socket-seen <<<"$out" || fail "the socket is in the sandbox without a request: $out"
grep -q 'docker=none container=none' <<<"$out" || fail "the sandbox keeps DOCKER_HOST without a request: $out"
out=$(box reads "$check" DOCKER_HOST="unix://$socket" CONTAINER_HOST="unix://$socket")
! grep -q socket-seen <<<"$out" || fail "a worker that reads sees the socket without a request: $out"
grep -q 'docker=none container=none' <<<"$out" || fail "a worker that reads keeps DOCKER_HOST or CONTAINER_HOST without a request: $out"
# A worker that writes gets the container socket of its room at the place of the socket of the
# service, and without it no socket at all.
own=$(HOME="$fake" SCRATCHCREW_CACHE_DIR="$fake/.cache/scratchcrew" DOCKER_HOST="unix://$socket" "$SCRATCHCREW_SANDBOX_BIN" sandbox room make "$fake/work")
[ -S "$(dirname "$own")/c.sock" ] || fail "the room did not start its container socket: $(cat "$(dirname "$own")/c.log")"
out=$(box writes "$check" DOCKER_HOST="unix://$socket" SCRATCHCREW_SANDBOX_CONTAINERS=1 SCRATCHCREW_TMP="$own")
grep -q socket-seen <<<"$out" || fail "the socket is missing with SCRATCHCREW_SANDBOX_CONTAINERS=1: $out"
grep -q "container=unix://$socket" <<<"$out" || fail "podman gets no CONTAINER_HOST: $out"
out=$(box writes "$check" DOCKER_HOST="unix://$socket" SCRATCHCREW_SANDBOX_CONTAINERS=1)
! grep -q socket-seen <<<"$out" || fail "a room without its container socket reaches the service: $out"

# The settings of scratchcrew.toml, as "scratchcrew delegate" writes them for a role, and the variables.
echo '{"read": ["~/other"], "containers": true}' >"$dir/sandbox.env"
out=$(box writes "cat ~/other/notes; $check; touch ~/.sdkman/candidates/x && echo wrote-sdkman" DOCKER_HOST="unix://$socket" SCRATCHCREW_SANDBOX_SETTINGS="$dir/sandbox.env" SCRATCHCREW_TMP="$own")
grep -q SECRET-REPOSITORY <<<"$out" || fail "a read setting does not show the folder: $out"
grep -q socket-seen <<<"$out" || fail "the containers setting does not pass the socket: $out"
! grep -q wrote-sdkman <<<"$out" || fail "the SDKMAN candidates are writable by default: $out"
echo '{"write": ["~/.sdkman/candidates"]}' >"$dir/sandbox-sdk.env"
out=$(box writes "touch ~/.sdkman/candidates/x && echo wrote-sdkman" SCRATCHCREW_SANDBOX_SETTINGS="$dir/sandbox-sdk.env")
grep -q wrote-sdkman <<<"$out" || fail "a write setting does not open the SDKMAN candidates: $out"
out=$(box writes "$check" DOCKER_HOST="unix://$socket" SCRATCHCREW_SANDBOX_SETTINGS="$dir/sandbox.env" SCRATCHCREW_SANDBOX_CONTAINERS=0 SCRATCHCREW_TMP="$own")
! grep -q socket-seen <<<"$out" || fail "the variable does not win over the setting: $out"
HOME="$fake" SCRATCHCREW_CACHE_DIR="$fake/.cache/scratchcrew" "$SCRATCHCREW_SANDBOX_BIN" sandbox room remove "$own"
out=$(box writes 'echo "token=${SCRATCHCREW_TOKEN:-none} key=${FAKE_KEY:-none}"' SCRATCHCREW_TOKEN=t FAKE_KEY=k SCRATCHCREW_SANDBOX_UNSET=FAKE_KEY)
grep -q 'token=none key=none' <<<"$out" || fail "the commands see a token or a key: $out"
out=$(box writes "$secrets" SCRATCHCREW_SANDBOX_HOME=0)
grep -q SECRET-KEY <<<"$out" || fail "SCRATCHCREW_SANDBOX_HOME=0 does not show the home folder: $out"
# Each command knows that it runs in the sandbox, so scratchcrew in it runs no second one.
grep -qx 'in-sandbox=1' <<<"$(box writes 'echo in-sandbox=${SCRATCHCREW_IN_SANDBOX:-}')" || fail "a command does not get SCRATCHCREW_IN_SANDBOX"
# A certificate bundle of the system that is a link, as some systems set it, stops no command.
if [ -L /etc/ssl/cert.pem ]; then
  out=$(box writes "echo ran-with-bundle" SSL_CERT_FILE=/etc/ssl/cert.pem)
  grep -q ran-with-bundle <<<"$out" || fail "a linked certificate bundle stops the commands: $out"
else
  echo "note: /etc/ssl/cert.pem is no link here, so a linked bundle is not tested"
fi
# A memory limit puts each command into a scope of the systemd of the user, with that limit.
if [ -n "${XDG_RUNTIME_DIR:-}" ] && systemd-run --user --scope --quiet true 2>/dev/null; then
  # The limit is read from the scope of a waiting command, so that no command has to exceed it:
  # the kernel would stop it, and the desktop would report each such stop.
  echo '{"memory_mb": 64}' >"$dir/sandbox-memory.env"
  box writes 'sleep 8; echo small-ok' SCRATCHCREW_SANDBOX_SETTINGS="$dir/sandbox-memory.env" XDG_RUNTIME_DIR="$XDG_RUNTIME_DIR" >"$dir/memory.out" &
  waiter=$!
  limit=""
  for _ in $(seq 1 30); do
    pid=$(pgrep -n -f "^(/[^ ]*/)?bwrap .*sleep 8; echo small-ok" || true)
    group=${pid:+$(cut -d: -f3 "/proc/$pid/cgroup" 2>/dev/null)}
    limit=${group:+$(cat "/sys/fs/cgroup$group/memory.max" 2>/dev/null)}
    [ -z "$limit" ] || break
    sleep 0.2
  done
  wait "$waiter" || true
  [ "$limit" = 67108864 ] || fail "the command does not run with the memory limit: '$limit'"
  grep -qx small-ok "$dir/memory.out" || fail "a command fails under the memory limit: $(cat "$dir/memory.out")"
else
  echo "note: no systemd of the user here, so the memory limit is not tested"
fi
echo "ok: the wrapper hides the home folder, keeps the toolchains and caches, and passes the socket only on request"
