# shellcheck shell=bash disable=SC2034
# Shared setup of the tests of "scratchcrew run". A script sources it, after it sets set -euo pipefail. It
# gives the test folder, fail, the settings of scratchcrew, the fake model server, and settings for each
# scratchcrew run. It needs crewhand, git, python3 and a built scratchcrew (SCRATCHCREW_BIN, or the debug build).
here=$(dirname "$(realpath "${BASH_SOURCE[1]}")")
dir=$(mktemp -d)
[ -z "${KEEP:-}" ] || echo "kept: $dir"
scratchcrew=${SCRATCHCREW_BIN:-$here/../../app/target/debug/scratchcrew}
server="" runner="" port=""
trap '[ -z "$runner" ] || kill "$runner" 2>/dev/null || true; [ -z "$server" ] || kill "$server"; [ -n "${KEEP:-}" ] || remove_dir "$dir"' EXIT
fail() { echo "FAIL: $1" >&2; exit 1; }
[ -x "$scratchcrew" ] || fail "missing $scratchcrew. Run: cargo build in app"

# shellcheck source=model.sh
. "$here/model.sh"
start_model_server "$dir/log.jsonl"
mkdir -p "$dir/cfg"
printf 'worker_dir = "%s"\n[llm]\nbase_url = "http://127.0.0.1:%s/v1"\napi_key_env = "FAKE_KEY"\n\n[roles.coder]\nparallel = 4\n' "$(dirname "$here")" "$port" >"$dir/cfg/scratchcrew.toml"
echo test-token >"$dir/cfg/token"
settings=(FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" SCRATCHCREW_INDEX=0 SCRATCHCREW_TIMEOUT=180
  SCRATCHCREW_WORKTREES="$dir/worktrees" SCRATCHCREW_EVENTS="$dir/events.jsonl")
# The options of a run that looks at its jobs often, so that a script waits only for the workers.
quick=(--poll-ms 100)

# A repository with one commit in the folder $1.
new_repo() {
  mkdir -p "$1"
  echo start >"$1/README.txt"
  git -C "$1" init -q
  git -C "$1" add .
  git -C "$1" -c user.name=test -c user.email=test@localhost commit -qm start
}
