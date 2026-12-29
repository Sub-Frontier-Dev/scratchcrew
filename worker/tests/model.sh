# shellcheck shell=bash disable=SC2034 # server and port are for the script that sources this file
# The fake model server, free ports, the probe of pasta and the end of the tests. A script or a shared
# setup sources it. Tests that run at the same time each get their own ports, so they never reach
# the server of another.
model_tests=$(dirname "$(realpath "${BASH_SOURCE[0]}")")

# A TCP port on 127.0.0.1 that no program uses now, for a server that cannot pick its own.
free_port() { python3 -Ic 'import socket; s = socket.socket(); s.bind(("127.0.0.1", 0)); print(s.getsockname()[1])'; }

# start_model_server LOG: starts fake_model.py, which logs each request to LOG, and sets server
# and port. The port is PORT if it is set. Else the server takes a free port itself and names it
# in a file, so that no other test can take that port in between.
start_model_server() {
  local named=$1.port
  rm -f "$named"
  python3 -I "$model_tests/fake_model.py" "${PORT:-0}" "$1" "$named" &
  server=$!
  for _ in $(seq 100); do [ -s "$named" ] && break; sleep 0.1; done
  [ -s "$named" ] || { echo "FAIL: the fake model server did not start" >&2; exit 1; }
  port=$(<"$named")
}

# old_pasta SCRATCHCREW: true if this pasta cannot forward the published ports of containers, as on
# some long-term releases. A role with the container socket then needs the network of the computer.
old_pasta() {
  grep -q 'Update the package passt' <<<"$(SCRATCHCREW_SANDBOX_BIN=$1 SCRATCHCREW_SANDBOX_CONTAINERS=1 "$model_tests/../sandbox/bwrap-keep-tmp" \
    --ro-bind / / --dev /dev --unshare-pid --proc /proc --die-with-parent --tmpfs /tmp -- true 2>&1)"
}

# remove_dir DIR: removes the test folder. A job of the index goes on after the command that started it, and it
# writes there.
remove_dir() {
  local dir=$1
  for _ in $(seq 200); do pgrep -f " index --(related|docs) .*$dir" >/dev/null || break; sleep 0.1; done
  rm -rf "$dir"
}
