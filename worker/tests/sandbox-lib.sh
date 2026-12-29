# shellcheck shell=bash disable=SC2034
# Shared setup of the tests of the sandbox: a fake home folder with secrets, the wrapper, and box
# for one command in the sandbox. A script sources it, after it sets set -euo pipefail. It needs
# bwrap and python3, and ends the script with a note where bwrap does not work.

# These would lead past the fake home folder. Some systems set them, such as the machines of GitHub.
unset XDG_CONFIG_HOME XDG_CACHE_HOME XDG_STATE_HOME XDG_DATA_HOME
here=$(dirname "$(realpath "${BASH_SOURCE[1]}")")
wrapper=$here/../sandbox/bwrap-keep-tmp
# The wrapper starts each command through "scratchcrew sandbox run", which reads the view of the sandbox.
scratchcrew=${SCRATCHCREW_BIN:-$here/../../app/target/release/scratchcrew}
export SCRATCHCREW_SANDBOX_BIN=$scratchcrew
if ! bwrap --ro-bind / / true 2>/dev/null; then
  echo "skip: bwrap does not work here, so the sandbox is not tested"
  exit 0
fi
# The sandbox hides /tmp. A fake home folder there would be hidden for the wrong reason.
dir=$(mktemp -d -p /var/tmp)
[ -z "${KEEP:-}" ] || echo "kept: $dir"
server="" port=""
trap '[ -z "$server" ] || kill "$server"; [ -n "${KEEP:-}" ] || remove_dir "$dir"' EXIT
fail() { echo "FAIL: $1" >&2; exit 1; }
# shellcheck source=model.sh
. "$here/model.sh"

fake=$dir/home
mkdir -p "$fake/.ssh" "$fake/.scratchcrew" "$fake/.config/scratchcrew" "$fake/.sdkman/candidates/java/bin" "$fake/other" \
  "$fake/.cache/scratchcrew/workers/gradle" "$fake/.cache/scratchcrew/rooms" "$fake/work" "$dir/run/podman"
echo SECRET-KEY >"$fake/.ssh/id_ed25519"
echo SECRET-CREDENTIALS >"$fake/.scratchcrew/.credentials.yaml"
echo SECRET-TOKEN >"$fake/.config/scratchcrew/token"
echo SECRET-REPOSITORY >"$fake/other/notes"
echo 'gpu = "auto"' >"$fake/.config/scratchcrew/scratchcrew.toml"
echo work-file >"$fake/work/a.txt"
printf '#!/bin/sh\necho java-runs\n' >"$fake/.sdkman/candidates/java/bin/java"
chmod +x "$fake/.sdkman/candidates/java/bin/java"
# This room starts without a container service, also on a computer that has one: a room with a
# service starts its container socket, and the tests of a room without that socket need this one.
tmp=$(HOME="$fake" SCRATCHCREW_CACHE_DIR="$fake/.cache/scratchcrew" DOCKER_HOST="unix://$dir/run/no-service.sock" "$SCRATCHCREW_SANDBOX_BIN" sandbox room make "$fake/work")
socket=$dir/run/podman/podman.sock
python3 -c 'import socket, sys; socket.socket(socket.AF_UNIX).bind(sys.argv[1])' "$socket"

# The arguments that crewhand gives its runner, for a worker that writes and for one that reads.
writes=(--ro-bind / / --dev /dev --unshare-pid --proc /proc --die-with-parent --tmpfs /tmp --bind "$fake/work" "$fake/work")
reads=(--ro-bind / / --dev /dev --unshare-pid --proc /proc --die-with-parent --tmpfs /tmp --ro-bind "$fake/work" "$fake/work")
# The profile of a worker that only reads from a harness without the private /tmp.
reads_old=(--ro-bind / / --dev /dev --unshare-pid --proc /proc --die-with-parent)
# A profile with a bind but no /tmp of its own, which no harness gives: the wrapper fails closed.
binds_only=(--ro-bind / / --dev /dev --unshare-pid --proc /proc --die-with-parent --bind "$fake/work" "$fake/work")
box() { # writes|reads, command, more variables
  local profile=("${writes[@]}") command=$2
  [ "$1" = writes ] || profile=("${reads[@]}")
  [ "$1" != reads_old ] || profile=("${reads_old[@]}")
  [ "$1" != binds_only ] || profile=("${binds_only[@]}")
  # crewhand binds the folder of the kept long outputs of a worker that only reads at /tmp/crewhand-out.
  [ "$1" != reads_kept ] || profile=("${reads[@]}" --ro-bind-try "$tmp/crewhand-out" /tmp/crewhand-out)
  shift 2
  (cd "$fake/work" && env -u DOCKER_HOST -u CONTAINER_HOST -u SCRATCHCREW_SANDBOX_HOME -u SCRATCHCREW_SANDBOX_CONTAINERS HOME="$fake" \
    XDG_RUNTIME_DIR="$dir/run" SCRATCHCREW_TMP="$tmp" SCRATCHCREW_WRITABLE="$fake/.cache/scratchcrew/workers" SCRATCHCREW_SANDBOX_OWN="$fake/work" \
    "$@" "$wrapper" "${profile[@]}" -- bash -c "$command" 2>&1) || true
}
secrets='cat ~/.ssh/id_ed25519 ~/.scratchcrew/.credentials.yaml ~/.config/scratchcrew/token ~/other/notes'
