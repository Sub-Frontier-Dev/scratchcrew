#!/usr/bin/env bash
# Tests the way of a reviewer to the code of before the change, in the real sandbox of each role
# that reviews code: its task names the commit, git show and git archive read it, and git worktree
# fails on the read-only git folder. It uses a fake model and needs bwrap, crewhand and git.
# Run it from any folder: worker/tests/review-base.sh
set -euo pipefail
# shellcheck source-path=SCRIPTDIR source=lib.sh
. "$(dirname "$(realpath "$0")")/lib.sh"
if ! bwrap --ro-bind / / true 2>/dev/null; then
  echo "skip: bwrap does not work here, so the sandbox of the reviewers is not tested"
  exit 0
fi
start_model
commit() { git -C "$1" -c user.name=test -c user.email=test@localhost commit -qam "$2"; }
echo 'class UserRepository { fun findActive() = listOf("new") }' >"$dir/repo/src/UserRepository.kt"
commit "$dir/repo" change

# probe ROLE BASE WAY MORE...: a reviewer of ROLE runs the commands of WAY with the commit BASE. Its
# first message must name BASE, the old file must come back, and git worktree must fail.
probe() {
  local role=$1 base=$2 way=$3
  shift 3
  : >"$dir/log.jsonl"
  printf '## Task\n\nPROBE-BASH: git worktree add --detach /tmp/old HEAD 2>&1 | tail -1; %s\nPROBE-READ: %s\n' "$way" "$dir/$role.md" >"$dir/$role.md"
  out=$(run "$role" "$dir/$role.md" "$@" 2>"$dir/err") || fail "the $role failed: $(tail -3 "$dir/err")"
  grep -qF "The code of before the change is the commit \`$base\`." "$dir/log.jsonl" || fail "the task of the $role does not name the commit $base"
  grep -q 'listOf<String>()' <<<"$out" || fail "the $role cannot read the code of before the change: $out"
  grep -qi 'read-only' <<<"$out" || fail "git worktree of the $role did not fail on the read-only git folder: $out"
}

# A task-reviewer in its copy, which starts from the change as one commit, as the review loop makes it.
head=$(git -C "$dir/repo" rev-parse HEAD)
probe task-reviewer 'HEAD~1' 'git show HEAD~1:src/UserRepository.kt' START_COMMIT="$head" CHANGE_BASE="$head~1"
echo "ok: a task-reviewer reads the code of before the change with git show"

# The final reviewer of staged work, as after scratchcrew take: its copy holds the staged change as
# its last commit.
echo 'class UserRepository { fun findActive() = listOf("staged") }' >"$dir/repo/src/UserRepository.kt"
git -C "$dir/repo" add -A
git -C "$dir/repo" reset -q --soft HEAD~1
probe final-reviewer 'HEAD~1' 'mkdir -p /tmp/base && git archive HEAD~1 | tar -x -C /tmp/base; cat /tmp/base/src/UserRepository.kt'
echo "ok: a final reviewer writes the code of before the change into a folder below /tmp with git archive"

# A reviewer in the work tree of a worker, which it only reads: the change is not committed there,
# and each command gets an empty /tmp, so one command writes the old code and reads it.
git -C "$dir/repo" reset -q --hard
git -C "$dir/repo" worktree add -q "$dir/tree"
echo 'class UserRepository { fun findActive() = listOf("worker") }' >"$dir/tree/src/UserRepository.kt"
probe reviewer 'HEAD' 'mkdir -p /tmp/base && git archive HEAD | tar -x -C /tmp/base && cat /tmp/base/src/UserRepository.kt; touch src/written 2>/dev/null' WORKTREE="$dir/tree"
[ ! -e "$dir/tree/src/written" ] || fail "the reviewer wrote into the work tree of the worker"
[ "$(cat "$dir/tree/src/UserRepository.kt")" = 'class UserRepository { fun findActive() = listOf("worker") }' ] || fail "the change of the worker changed"
echo "ok: a reviewer of a work tree that it cannot write reads the code of before the change in one command"
