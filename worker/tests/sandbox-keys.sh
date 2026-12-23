#!/usr/bin/env bash
# Tests who gets the keys of the model servers: a worker works with the key of its own server, and
# its commands and the check commands of scratchcrew run see no key that scratchcrew.toml names and none of the
# orchestrator. It uses a fake model. Run it from any folder: worker/tests/sandbox-keys.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$(realpath "$0")")/lib.sh"
start_model
keys=(MAIN_KEY=main-value OPENAI_API_KEY=sub-value THIRD_KEY=third-value PLAN_KEY=scheduler-value ANTHROPIC_API_KEY=orchestrator-value)
cat >"$dir/cfg/scratchcrew.toml" <<TOML
worker_dir = "$(dirname "$here")"
[llm]
base_url = "http://127.0.0.1:1/v1"
api_key_env = "MAIN_KEY"
scheduler_token_env = "PLAN_KEY"
[endpoints.sub]
base_url = "http://127.0.0.1:$port/v1"
api_key_env = "OPENAI_API_KEY"
[endpoints.third]
base_url = "http://127.0.0.1:2/v1"
api_key_env = "THIRD_KEY"
[roles.coder]
endpoint = "sub"
TOML

# The harness of the worker is a script that notes its keys and then starts crewhand.
printf '#!/bin/sh\nenv >"%s/harness.env"\nexec "%s" "$@"\n' "$dir" "$(command -v "${CREWHAND_BIN:-crewhand}")" >"$dir/crewhand" && chmod +x "$dir/crewhand"
printf '## Task\n\nPROBE-BASH: env; echo probe-ran\nPROBE-READ: x\n' >"$dir/env.md"
out=$(run coder "$dir/env.md" "${keys[@]}" CREWHAND_BIN="$dir/crewhand" 2>"$dir/err") || fail "the coder failed: $(tail -3 "$dir/err")"
grep -q '^OPENAI_API_KEY=sub-value$' "$dir/harness.env" || fail "the worker does not get the key of its server"
! grep -q orchestrator-value "$dir/harness.env" || fail "the worker gets a key of the orchestrator"
grep -q 'probe-ran' "$dir/log.jsonl" || fail "the command of the coder did not run: $out"
! grep -o '[A-Z_]*=[a-z]*-value' "$dir/log.jsonl" || fail "a command of the worker reads a key"

git -C "$dir/repo" worktree add -q "$dir/tree"
out=$(env "${keys[@]}" SCRATCHCREW_CONFIG_DIR="$dir/cfg" "$scratchcrew" check --role coder "$dir/repo" "$dir/tree" 'env; echo check-ran' 2>&1) || fail "the check failed: $out"
grep -q '^check-ran$' <<<"$out" && ! grep -- '-value$' <<<"$out" || fail "a check command reads a key"
echo "ok: a worker has the key of its server, and no command reads a key"
