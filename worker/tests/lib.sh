# shellcheck shell=bash disable=SC2034
# Shared setup of the test scripts in this folder. A script sources it, after it sets
# set -euo pipefail. It gives the test folder, fail, and with start_model a repository, settings and
# the fake model server, run for one worker, and workers_show to wait for a line of scratchcrew workers.
here=$(dirname "$(realpath "${BASH_SOURCE[1]}")")
checks=$here/../checks
scratchcrew=${SCRATCHCREW_BIN:-$here/../../app/target/release/scratchcrew}
dir=$(mktemp -d)
[ -z "${KEEP:-}" ] || echo "kept: $dir"
server="" port=""
trap '[ -z "$server" ] || kill "$server"; [ -n "${KEEP:-}" ] || remove_dir "$dir"' EXIT
fail() { echo "FAIL: $1" >&2; exit 1; }
# shellcheck source=model.sh
. "$here/model.sh"

# A repository, the settings of scratchcrew and the fake model server.
start_model() {
  start_model_server "$dir/log.jsonl"
  mkdir -p "$dir/cfg" "$dir/repo/src"
  printf 'worker_dir = "%s"\n[llm]\nbase_url = "http://127.0.0.1:%s/v1"\napi_key_env = "FAKE_KEY"\n\n[roles.coder]\ncontext_window = 100000\nparallel = 6\n' "$(dirname "$here")" "$port" >"$dir/cfg/scratchcrew.toml"
  echo test-token >"$dir/cfg/token"
  echo 'class UserRepository { fun findActive() = listOf<String>() }' >"$dir/repo/src/UserRepository.kt"
  git -C "$dir/repo" init -q
  git -C "$dir/repo" add .
  git -C "$dir/repo" -c user.name=test -c user.email=test@localhost commit -qm start
}

# Lists the workers into the file until a line matches the pattern. Fails after a minute.
workers_show() { # file of the list, pattern
  for _ in $(seq 1 60); do
    env SCRATCHCREW_EVENTS="$dir/events.jsonl" "$scratchcrew" workers >"$1" 2>&1 || true
    grep -q "$2" "$1" && return 0
    sleep 1
  done
  return 1
}

run() { # role, task file, more settings
  local role=$1 task=$2
  shift 2
  (cd "$dir/repo" && env FAKE_KEY=x SCRATCHCREW_CONFIG_DIR="$dir/cfg" SCRATCHCREW_URL="http://127.0.0.1:1/mcp" SCRATCHCREW_INDEX=0 \
    SCRATCHCREW_TIMEOUT=180 SCRATCHCREW_WORKTREES="$dir/worktrees" SCRATCHCREW_EVENTS="$dir/events.jsonl" "$@" "$scratchcrew" delegate "$role" "$task")
}
