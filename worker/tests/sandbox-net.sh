#!/usr/bin/env bash
# Tests the own network of the commands: each worker has its own loopback, reaches only the named
# ports of the computer, and no command runs without its namespace. It needs pasta (package passt).
# The test of containers needs Podman and the image busybox, and says so if they are missing.
# Run it from any folder: worker/tests/sandbox-net.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=sandbox-lib.sh
. "$(dirname "$(realpath "$0")")/sandbox-lib.sh"
command -v pasta >/dev/null || { echo "skip: pasta is not installed, so the own network is not tested"; exit 0; }

# Servers of the computer end by themselves, so that a failed test leaves none behind.
mkdir -p "$dir/www" && echo served >"$dir/www/x"
host_server() { timeout 60 python3 -m http.server "$1" --bind 127.0.0.1 -d "$dir/www" >/dev/null 2>&1 & }
get() { echo "curl -s --max-time 2 http://$1/x || echo unreachable"; }

# Two commands bind one fixed port at the same time.
p=$(free_port)
bind="python3 -Ic 'import socket, time; s = socket.socket(); s.bind((\"127.0.0.1\", $p)); s.listen(); print(\"bound\"); time.sleep(3)'"
box writes "$bind" >"$dir/a.out" &
first=$!
box writes "$bind" >"$dir/b.out" &
wait "$first" $!
[ "$(cat "$dir/a.out" "$dir/b.out")" = "$(printf 'bound\nbound')" ] || fail "two commands cannot bind port $p at once: $(cat "$dir/a.out" "$dir/b.out")"
echo "ok: two commands bind the same port at the same time"

# A server in one sandbox is not reachable from another sandbox, nor from the computer. With one
# namespace for both, as for the commands of one worker, it is.
# The server box says when its server answers, and stays until the test is done with it.
up=$fake/work/server-up
stop=$fake/work/server-stop
serve="cd /tmp && echo served >x && (timeout 60 python3 -m http.server $p --bind 127.0.0.1 >/dev/null 2>&1 &)
  for _ in \$(seq 100); do curl -s --max-time 2 http://127.0.0.1:$p/x && break; sleep 0.1; done
  touch $up; for _ in \$(seq 300); do [ -e $stop ] && break; sleep 0.1; done"
start_server() { # output file, more variables of the box
  local out=$1
  shift
  rm -f "$up" "$stop"
  box writes "$serve" "$@" >"$out" &
  server_box=$!
  for _ in $(seq 150); do
    [ -e "$up" ] && return
    sleep 0.1
  done
  fail "the server in the sandbox did not start: $(cat "$out")"
}
start_server "$dir/server.out"
other=$(box writes "$(get "127.0.0.1:$p")")
from_host=$(curl -s --max-time 2 "http://127.0.0.1:$p/x" || echo unreachable)
touch "$stop"
wait "$server_box"
grep -qx served "$dir/server.out" || fail "the server in the sandbox did not answer itself: $(cat "$dir/server.out")"
[ "$other" = unreachable ] || fail "a server of one sandbox answers another sandbox: $other"
[ "$from_host" = unreachable ] || fail "a server of a sandbox answers the computer: $from_host"
holder=$("$SCRATCHCREW_SANDBOX_BIN" sandbox net --until $$)
start_server "$dir/server.out" SCRATCHCREW_SANDBOX_NET="$holder"
same=$(box writes "$(get "127.0.0.1:$p")" SCRATCHCREW_SANDBOX_NET="$holder")
touch "$stop"
wait "$server_box"
[ "$same" = served ] || fail "two commands of one worker do not reach each other: $same"
echo "ok: a server is reachable inside its worker only"

# The proxy in HTTP_PROXY is reachable. Another port of the computer is not, unless host_ports or
# the network of the computer opens it.
proxy=$(free_port) closed=$(free_port)
host_server "$proxy"
host_server "$closed"
sleep 1
out=$(box writes "$(get "127.0.0.1:$proxy"); $(get "127.0.0.1:$closed")" HTTP_PROXY="http://w-1:x@127.0.0.1:$proxy")
[ "$out" = "$(printf 'served\nunreachable')" ] || fail "the proxy is not reachable, or a port that nothing names is: $out"
python3 -Ic 'import json, sys; print(json.dumps({"host_ports": [int(sys.argv[1])]}))' "$closed" >"$dir/ports.json"
out=$(box reads "$(get "127.0.0.1:$closed")" SCRATCHCREW_SANDBOX_SETTINGS="$dir/ports.json")
[ "$out" = served ] || fail "host_ports does not open a port of the computer: $out"
out=$(box writes "$(get "127.0.0.1:$closed")" SCRATCHCREW_SANDBOX_HOST_NETWORK=1)
[ "$out" = served ] || fail "SCRATCHCREW_SANDBOX_HOST_NETWORK=1 does not give the network of the computer: $out"
echo '{"host_network": true}' >"$dir/host.json"
out=$(box writes "$(get "127.0.0.1:$closed")" SCRATCHCREW_SANDBOX_SETTINGS="$dir/host.json" SCRATCHCREW_SANDBOX_HOST_NETWORK=yes)
[ "$out" = unreachable ] || fail "a variable other than 1 or 0 does not keep the own network: $out"
echo "ok: the commands reach the proxy and the named ports of the computer only"

# A server of the computer on all its addresses is not reachable through the main address of the
# computer either: pasta gives the namespace a copy of that address, so it leads back inside. It copies
# the interface of the default route only. docs/isolation.md names the other addresses, such as a VPN.
device=$(ip -4 route show default 2>/dev/null | sed -n '1s/.* dev \([^ ]*\).*/\1/p')
address=$([ -z "$device" ] || ip -4 -o addr show dev "$device" scope global | awk '{print $4}' | cut -d/ -f1 | head -1)
if [ -n "$address" ]; then
  wide=$(free_port)
  timeout 30 python3 -m http.server "$wide" --bind 0.0.0.0 -d "$dir/www" >/dev/null 2>&1 &
  sleep 1
  through=$(box writes "$(get "$address:$wide")")
  [ "$through" = unreachable ] || fail "a server of the computer answers through the address $address: $through"
  echo "ok: the address of the computer does not lead to its servers"
else
  echo "note: no default route or no IPv4 address on it, so the address of the computer is not tested"
fi

# Fail closed: without its namespace, no command runs.
gone=$(sh -c 'echo $$')
mkdir -p "$dir/bin" && printf '#!/bin/sh\necho pasta-fails >&2\nexit 1\n' >"$dir/bin/pasta" && chmod +x "$dir/bin/pasta"
for case in "SCRATCHCREW_SANDBOX_NET=$gone" "SCRATCHCREW_SANDBOX_NET=$$" "PATH=$dir/bin:$PATH"; do
  out=$(box writes 'echo ran' "$case")
  ! grep -q '^ran$' <<<"$out" || fail "a command runs without its own network ($case): $out"
done
grep -q 'scratchcrew-sandbox: no own network' <<<"$out" || fail "no message when pasta fails: $out"
echo "ok: no command runs without its own network"

# A port that the container service publishes is reachable with the container setting only.
image=docker.io/library/busybox
if command -v podman >/dev/null && podman image exists "$image" 2>/dev/null; then
  id=$(podman run -d --rm -p 127.0.0.1::8080 "$image" sh -c 'echo served >/tmp/x; timeout 30 httpd -f -p 8080 -h /tmp')
  published=$(podman port "$id" 8080/tcp)
  sleep 1
  out=$(box writes "sleep 1.5; $(get "${published}"); $(get "localhost:${published##*:}")" SCRATCHCREW_SANDBOX_CONTAINERS=1)
  closed_out=$(box writes "sleep 1.5; $(get "${published}")")
  podman rm -f -t 0 "$id" >/dev/null
  [ "$out" = "$(printf 'served\nserved')" ] || fail "a published port of a container is not reachable with the container setting: $out"
  [ "$closed_out" = unreachable ] || fail "a published port of a container is reachable without the container setting: $closed_out"
  echo "ok: a published port of a container is reachable with the container setting only"
else
  # CI gets both, so there a missing one is a fault of its setup and no reason to leave the test out.
  [ -z "${CI:-}" ] || fail "no podman or no image $image on CI"
  echo "note: no podman or no image $image here, so the ports of containers are not tested"
fi
