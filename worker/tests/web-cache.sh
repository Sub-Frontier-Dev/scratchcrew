#!/usr/bin/env bash
# Tests that the commands of workers get the caching proxy of scratchcrew serve, with a fake model
# server and no network. It needs crewhand, git, python3 and a built scratchcrew (SCRATCHCREW_BIN, or the debug
# build). Run it from any folder: worker/tests/web-cache.sh
#
# scratchcrew serve runs with [web_cache] on. A coder in its bwrap sandbox and a researcher in the
# read-only sandbox each run "env" in their shell, and the fake model reports what they saw.
set -euo pipefail
here=$(dirname "$(realpath "$0")")
dir=$(mktemp -d)
[ -z "${KEEP:-}" ] || echo "kept: $dir"
scratchcrew=${SCRATCHCREW_BIN:-$here/../../app/target/debug/scratchcrew}
pids=()
# shellcheck disable=SC2154
trap 'for p in "${pids[@]}"; do kill "$p" 2>/dev/null || true; done; [ -n "${KEEP:-}" ] || rm -rf "$dir"' EXIT
fail() { echo "FAIL: $1" >&2; exit 1; }
[ -x "$scratchcrew" ] || fail "missing $scratchcrew. Run: cargo build in app"
# shellcheck source-path=SCRIPTDIR source=model.sh
. "$here/model.sh"
start_model_server "$dir/log.jsonl"
pids+=("$server")
mcp=${MCP_PORT:-$(free_port)}
proxy=${PROXY_PORT:-$(free_port)}

mkdir -p "$dir/cfg" "$dir/repo"
cat >"$dir/cfg/scratchcrew.toml" <<EOF
worker_dir = "$(dirname "$here")"
listen = "127.0.0.1:$mcp"
[llm]
base_url = "http://127.0.0.1:$port/v1"
api_key_env = "FAKE_KEY"
[web_cache]
enabled = true
listen = "127.0.0.1:$proxy"
EOF
echo test-token >"$dir/cfg/token"
echo hello >"$dir/repo/README"
git -C "$dir/repo" init -q
git -C "$dir/repo" add .
git -C "$dir/repo" -c user.name=test -c user.email=test@localhost commit -qm start
printf 'PROXY-ENV: show the proxy settings.\n' >"$dir/task.md"
export SCRATCHCREW_CONFIG_DIR=$dir/cfg SCRATCHCREW_STATE_DIR=$dir/state SCRATCHCREW_CACHE_DIR=$dir/cache

# The workers run without the code index, so the server needs no graph program.
SCRATCHCREW_INDEX=0 "$scratchcrew" serve 2>"$dir/serve.err" &
pids+=($!)
for _ in $(seq 50); do [ -s "$dir/state/web-cache-ca-bundle.pem" ] && break; sleep 0.2; done
[ -s "$dir/state/web-cache-ca-bundle.pem" ] || fail "scratchcrew serve wrote no CA bundle: $(tail -3 "$dir/serve.err")"

for role in coder researcher; do
  out=$(cd "$dir/repo" && env FAKE_KEY=x SCRATCHCREW_URL="http://127.0.0.1:$mcp/mcp" SCRATCHCREW_INDEX=0 \
    SCRATCHCREW_TIMEOUT=120 SCRATCHCREW_WORKTREES="$dir/worktrees" SCRATCHCREW_EVENTS="$dir/events.jsonl" "$scratchcrew" delegate "$role" "$dir/task.md" 2>"$dir/$role.err") ||
    fail "the $role failed: $(tail -3 "$dir/$role.err")"
  grep -q "HTTPS_PROXY=http://w-[0-9]*-[0-9]*:x@127.0.0.1:$proxy" <<<"$out" || fail "the $role saw no proxy: $out"
  grep -q "https_proxy=http://w-" <<<"$out" || fail "the $role saw no lowercase proxy: $out"
  grep -q "SSL_CERT_FILE=$dir/state/web-cache-ca-bundle.pem" <<<"$out" || fail "the $role saw no CA bundle: $out"
  grep -q "NODE_EXTRA_CA_CERTS=$dir/state/web-cache-ca-bundle.pem" <<<"$out" || fail "the $role saw no bundle for Node: $out"
  grep -q "NO_PROXY=[^ ]*127.0.0.1" <<<"$out" || fail "the $role saw no NO_PROXY: $out"
done

# The commands run in a network of their own, and still reach the proxy on the loopback of the
# computer. The proxy answers a request for a host that does not exist with an error status.
# shellcheck disable=SC2016 # the command expands HTTPS_PROXY inside the sandbox
printf '## Task\n\nPROBE-BASH: curl -s -o /dev/null -w "proxy-answered-%%{http_code}" --noproxy "" -x "$HTTPS_PROXY" http://site.invalid/\nPROBE-READ: %s\n' "$dir/proxy.md" >"$dir/proxy.md"
for role in coder researcher; do
  out=$(cd "$dir/repo" && env FAKE_KEY=x SCRATCHCREW_URL="http://127.0.0.1:$mcp/mcp" SCRATCHCREW_INDEX=0 \
    SCRATCHCREW_TIMEOUT=120 SCRATCHCREW_WORKTREES="$dir/worktrees" SCRATCHCREW_EVENTS="$dir/events.jsonl" "$scratchcrew" delegate "$role" "$dir/proxy.md" 2>"$dir/$role.err") ||
    fail "the $role failed: $(tail -3 "$dir/$role.err")"
  grep -q "proxy-answered-[1-9]" <<<"$out" || fail "a command of the $role does not reach the proxy: $out"
done

# Without a running proxy, a worker gets no proxy and still works.
kill "${pids[1]}"
wait "${pids[1]}" 2>/dev/null || true
out=$(cd "$dir/repo" && env FAKE_KEY=x SCRATCHCREW_URL="http://127.0.0.1:$mcp/mcp" SCRATCHCREW_INDEX=0 \
  SCRATCHCREW_TIMEOUT=120 SCRATCHCREW_EVENTS="$dir/events.jsonl" "$scratchcrew" delegate researcher "$dir/task.md" 2>"$dir/off.err") ||
  fail "the researcher without proxy failed: $(tail -3 "$dir/off.err")"
! grep -q "HTTPS_PROXY=http://w-" <<<"$out" || fail "a worker got a proxy that does not run: $out"
grep -q "scratchcrew serve does not answer" "$dir/off.err" || fail "no warning about the missing proxy"
echo "ok: workers of both sandboxes get the proxy and the CA bundle, and reach the proxy from their own network"
